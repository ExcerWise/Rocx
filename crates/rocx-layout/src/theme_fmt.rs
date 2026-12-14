//! DrawingML `<a:fmtScheme>` parsing, `<a:hslClr>`/`<a:sysClr>`/`<a:prstClr>` resolution,
//! and complete OOXML color transform evaluation (`ECMA-376 §20.1.2.3`).

use rocx_contracts::{Angle60k, Percentage1000};
use rocx_store::{OoxmlElement, OoxmlNode};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::theme::{RgbColor, ThemeCatalog, hsl_to_rgb, rgb_to_hsl};

const MAX_FMT_STYLE_ENTRIES: usize = 32;
const MAX_COLOR_TRANSFORMS: usize = 32;
const MAX_FMT_GRAD_STOPS: usize = 32;
const MAX_FMT_CUSTOM_DASH: usize = 16;

/// Single OOXML DrawingML color transform operation (`ECMA-376 §20.1.2.3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ColorTransformOp {
    Hue(i32),
    HueOff(i32),
    HueMod(i32),
    Sat(i32),
    SatOff(i32),
    SatMod(i32),
    Lum(i32),
    LumOff(i32),
    LumMod(i32),
    Alpha(i32),
    AlphaOff(i32),
    AlphaMod(i32),
    Red(i32),
    RedOff(i32),
    RedMod(i32),
    Green(i32),
    GreenOff(i32),
    GreenMod(i32),
    Blue(i32),
    BlueOff(i32),
    BlueMod(i32),
    Comp,
    Inv,
    Gray,
    Gamma,
    InvGamma,
    Shade(i32),
    Tint(i32),
}

impl ColorTransformOp {
    /// Parses a single color modifier element (`<a:lumMod val="..."/>`, `<w14:alpha val="..."/>`, etc.).
    #[must_use]
    pub fn from_element(el: &OoxmlElement) -> Option<Self> {
        let local = el.local_name.as_ref();
        match local {
            "comp" => return Some(Self::Comp),
            "inv" => return Some(Self::Inv),
            "gray" => return Some(Self::Gray),
            "gamma" => return Some(Self::Gamma),
            "invGamma" => return Some(Self::InvGamma),
            _ => {}
        }
        let raw_val = attr_local_str(el, "val")?;
        if matches!(local, "hue" | "hueOff") {
            let v = raw_val.trim().parse::<i64>().ok()?;
            let clamped = v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
            return Some(if local == "hue" {
                Self::Hue(clamped)
            } else {
                Self::HueOff(clamped)
            });
        }
        let val_100k = parse_pct_100k(raw_val)?;
        match local {
            "hueMod" => Some(Self::HueMod(val_100k)),
            "sat" => Some(Self::Sat(val_100k)),
            "satOff" => Some(Self::SatOff(val_100k)),
            "satMod" => Some(Self::SatMod(val_100k)),
            "lum" => Some(Self::Lum(val_100k)),
            "lumOff" => Some(Self::LumOff(val_100k)),
            "lumMod" => Some(Self::LumMod(val_100k)),
            "alpha" => Some(Self::Alpha(val_100k)),
            "alphaOff" => Some(Self::AlphaOff(val_100k)),
            "alphaMod" => Some(Self::AlphaMod(val_100k)),
            "red" => Some(Self::Red(val_100k)),
            "redOff" => Some(Self::RedOff(val_100k)),
            "redMod" => Some(Self::RedMod(val_100k)),
            "green" => Some(Self::Green(val_100k)),
            "greenOff" => Some(Self::GreenOff(val_100k)),
            "greenMod" => Some(Self::GreenMod(val_100k)),
            "blue" => Some(Self::Blue(val_100k)),
            "blueOff" => Some(Self::BlueOff(val_100k)),
            "blueMod" => Some(Self::BlueMod(val_100k)),
            "shade" => Some(Self::Shade(val_100k)),
            "tint" => Some(Self::Tint(val_100k)),
            _ => None,
        }
    }

    const fn is_hsl_op(self) -> bool {
        matches!(
            self,
            Self::Hue(_)
                | Self::HueOff(_)
                | Self::HueMod(_)
                | Self::Sat(_)
                | Self::SatOff(_)
                | Self::SatMod(_)
                | Self::Lum(_)
                | Self::LumOff(_)
                | Self::LumMod(_)
                | Self::Comp
                | Self::Shade(_)
                | Self::Tint(_)
        )
    }

    const fn tag_and_val(self) -> (u8, i32) {
        match self {
            Self::Hue(v) => (1, v),
            Self::HueOff(v) => (2, v),
            Self::HueMod(v) => (3, v),
            Self::Sat(v) => (4, v),
            Self::SatOff(v) => (5, v),
            Self::SatMod(v) => (6, v),
            Self::Lum(v) => (7, v),
            Self::LumOff(v) => (8, v),
            Self::LumMod(v) => (9, v),
            Self::Alpha(v) => (10, v),
            Self::AlphaOff(v) => (11, v),
            Self::AlphaMod(v) => (12, v),
            Self::Red(v) => (13, v),
            Self::RedOff(v) => (14, v),
            Self::RedMod(v) => (15, v),
            Self::Green(v) => (16, v),
            Self::GreenOff(v) => (17, v),
            Self::GreenMod(v) => (18, v),
            Self::Blue(v) => (19, v),
            Self::BlueOff(v) => (20, v),
            Self::BlueMod(v) => (21, v),
            Self::Comp => (22, 0),
            Self::Inv => (23, 0),
            Self::Gray => (24, 0),
            Self::Gamma => (25, 0),
            Self::InvGamma => (26, 0),
            Self::Shade(v) => (27, v),
            Self::Tint(v) => (28, v),
        }
    }
}

/// Parses an OOXML percentage (`"50000"` or `"50%"`) into 1000ths of a percent (`50_000`).
#[must_use]
pub(crate) fn parse_pct_100k(raw: &str) -> Option<i32> {
    let trimmed = raw.trim();
    if let Some(pct_str) = trimmed.strip_suffix('%') {
        let v = fast_float2::parse::<f64, _>(pct_str.trim()).ok()?;
        if !v.is_finite() {
            return None;
        }
        let scaled = (v * 1000.0).round();
        return Some(scaled.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32);
    }
    let v = trimmed.parse::<i64>().ok()?;
    Some(v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32)
}

fn srgb_to_linear(c: f64) -> f64 {
    let clamped = c.clamp(0.0, 1.0);
    if clamped <= 0.04045 {
        clamped / 12.92
    } else {
        ((clamped + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(c: f64) -> f64 {
    let clamped = c.clamp(0.0, 1.0);
    if clamped <= 0.003_130_8 {
        12.92 * clamped
    } else {
        1.055 * clamped.powf(1.0 / 2.4) - 0.055
    }
}

fn apply_hsl_op(h: &mut f64, s: &mut f64, l: &mut f64, op: ColorTransformOp) {
    match op {
        ColorTransformOp::Hue(v) => *h = (Angle60k(v).to_degrees() / 360.0).rem_euclid(1.0),
        ColorTransformOp::HueOff(v) => *h = (*h + Angle60k(v).to_degrees() / 360.0).rem_euclid(1.0),
        ColorTransformOp::HueMod(v) => {
            *h = (*h * Percentage1000(v).to_fraction().clamp(0.0, 100.0)).rem_euclid(1.0);
        }
        ColorTransformOp::Sat(v) => *s = Percentage1000(v).to_fraction().clamp(0.0, 1.0),
        ColorTransformOp::SatOff(v) => *s = (*s + Percentage1000(v).to_fraction()).clamp(0.0, 1.0),
        ColorTransformOp::SatMod(v) => {
            *s = (*s * Percentage1000(v).to_fraction().clamp(0.0, 10.0)).clamp(0.0, 1.0);
        }
        ColorTransformOp::Lum(v) => *l = Percentage1000(v).to_fraction().clamp(0.0, 1.0),
        ColorTransformOp::LumOff(v) => *l = (*l + Percentage1000(v).to_fraction()).clamp(0.0, 1.0),
        ColorTransformOp::LumMod(v) => {
            *l = (*l * Percentage1000(v).to_fraction().clamp(0.0, 10.0)).clamp(0.0, 1.0);
        }
        ColorTransformOp::Comp => *h = (*h + 0.5).rem_euclid(1.0),
        ColorTransformOp::Shade(v) => {
            let f = Percentage1000(v).to_fraction().clamp(0.0, 1.0);
            *l = (*l * f).clamp(0.0, 1.0);
        }
        ColorTransformOp::Tint(v) => {
            let f = Percentage1000(v).to_fraction().clamp(0.0, 1.0);
            *l = (*l * (1.0 - f) + f).clamp(0.0, 1.0);
        }
        _ => {}
    }
}

fn apply_rgb_op(r: &mut f64, g: &mut f64, b: &mut f64, op: ColorTransformOp) {
    let frac = |v: i32| Percentage1000(v).to_fraction();
    match op {
        ColorTransformOp::Red(v) => *r = frac(v).clamp(0.0, 1.0),
        ColorTransformOp::RedOff(v) => *r = (*r + frac(v)).clamp(0.0, 1.0),
        ColorTransformOp::RedMod(v) => *r = (*r * frac(v).clamp(0.0, 10.0)).clamp(0.0, 1.0),
        ColorTransformOp::Green(v) => *g = frac(v).clamp(0.0, 1.0),
        ColorTransformOp::GreenOff(v) => *g = (*g + frac(v)).clamp(0.0, 1.0),
        ColorTransformOp::GreenMod(v) => *g = (*g * frac(v).clamp(0.0, 10.0)).clamp(0.0, 1.0),
        ColorTransformOp::Blue(v) => *b = frac(v).clamp(0.0, 1.0),
        ColorTransformOp::BlueOff(v) => *b = (*b + frac(v)).clamp(0.0, 1.0),
        ColorTransformOp::BlueMod(v) => *b = (*b * frac(v).clamp(0.0, 10.0)).clamp(0.0, 1.0),
        ColorTransformOp::Inv => {
            *r = 1.0 - *r;
            *g = 1.0 - *g;
            *b = 1.0 - *b;
        }
        ColorTransformOp::Gray => {
            let y = (0.2126 * *r + 0.7152 * *g + 0.0722 * *b).clamp(0.0, 1.0);
            *r = y;
            *g = y;
            *b = y;
        }
        ColorTransformOp::Gamma => {
            *r = linear_to_srgb(*r);
            *g = linear_to_srgb(*g);
            *b = linear_to_srgb(*b);
        }
        ColorTransformOp::InvGamma => {
            *r = srgb_to_linear(*r);
            *g = srgb_to_linear(*g);
            *b = srgb_to_linear(*b);
        }
        _ => {}
    }
}

/// Applies an ordered slice of [`ColorTransformOp`]s onto `(color, alpha)`.
#[must_use]
pub(crate) fn apply_color_transforms(
    mut color: RgbColor,
    mut alpha: f32,
    ops: &[ColorTransformOp],
) -> (RgbColor, f32) {
    alpha = alpha.clamp(0.0, 1.0);
    let mut hsl_state: Option<(f64, f64, f64)> = None;
    for &op in ops.iter().take(MAX_COLOR_TRANSFORMS) {
        if apply_alpha_op(&mut alpha, op) {
            continue;
        }
        if op.is_hsl_op() {
            let (h, s, l) = hsl_state.get_or_insert_with(|| rgb_to_hsl(color));
            apply_hsl_op(h, s, l, op);
            continue;
        }
        if let Some((h, s, l)) = hsl_state.take() {
            color = hsl_to_rgb(h, s, l);
        }
        let (mut r, mut g, mut b) = (
            f64::from(color.r) / 255.0,
            f64::from(color.g) / 255.0,
            f64::from(color.b) / 255.0,
        );
        apply_rgb_op(&mut r, &mut g, &mut b, op);
        color = RgbColor::new(
            (r * 255.0).round().clamp(0.0, 255.0) as u8,
            (g * 255.0).round().clamp(0.0, 255.0) as u8,
            (b * 255.0).round().clamp(0.0, 255.0) as u8,
        );
    }
    if let Some((h, s, l)) = hsl_state {
        color = hsl_to_rgb(h, s, l);
    }
    (color, alpha)
}

fn apply_alpha_op(alpha: &mut f32, op: ColorTransformOp) -> bool {
    match op {
        ColorTransformOp::Alpha(v) => {
            *alpha = (Percentage1000(v).to_fraction() as f32).clamp(0.0, 1.0);
            true
        }
        ColorTransformOp::AlphaOff(v) => {
            *alpha = (*alpha + Percentage1000(v).to_fraction() as f32).clamp(0.0, 1.0);
            true
        }
        ColorTransformOp::AlphaMod(v) => {
            *alpha =
                (*alpha * (Percentage1000(v).to_fraction() as f32).clamp(0.0, 10.0)).clamp(0.0, 1.0);
            true
        }
        _ => false,
    }
}

/// Resolves an OOXML DrawingML `<a:sysClr val="..." lastClr="..."/>` color.
#[must_use]
pub(crate) fn resolve_sys_color(val: Option<&str>, last_clr: Option<&str>) -> Option<RgbColor> {
    if let Some(last) = last_clr
        .map(|s| s.trim().trim_start_matches('#'))
        .and_then(RgbColor::from_hex)
    {
        return Some(last);
    }
    let key = val?.trim();
    match key {
        "scrollBar" => Some(RgbColor::new(0xC8, 0xC8, 0xC8)),
        "background" => Some(RgbColor::new(0x00, 0x00, 0x00)),
        "activeCaption" => Some(RgbColor::new(0x99, 0xB4, 0xD1)),
        "inactiveCaption" => Some(RgbColor::new(0xBF, 0xCD, 0xDB)),
        "menu" | "menuBar" | "btnFace" => Some(RgbColor::new(0xF0, 0xF0, 0xF0)),
        "window" | "highlightText" | "btnHighlight" => Some(RgbColor::new(0xFF, 0xFF, 0xFF)),
        "windowFrame" => Some(RgbColor::new(0x64, 0x64, 0x64)),
        "menuText" | "windowText" | "captionText" | "btnText" | "inactiveCaptionText"
        | "infoText" => Some(RgbColor::new(0x00, 0x00, 0x00)),
        "activeBorder" => Some(RgbColor::new(0xB4, 0xB4, 0xB4)),
        "inactiveBorder" => Some(RgbColor::new(0xF4, 0xF7, 0xFC)),
        "appWorkspace" => Some(RgbColor::new(0xAB, 0xAB, 0xAB)),
        "highlight" => Some(RgbColor::new(0x00, 0x78, 0xD7)),
        "btnShadow" => Some(RgbColor::new(0xA0, 0xA0, 0xA0)),
        "grayText" => Some(RgbColor::new(0x6D, 0x6D, 0x6D)),
        "3dDkShadow" => Some(RgbColor::new(0x69, 0x69, 0x69)),
        "3dLight" => Some(RgbColor::new(0xE3, 0xE3, 0xE3)),
        "infoBk" => Some(RgbColor::new(0xFF, 0xFF, 0xE1)),
        "hotLight" => Some(RgbColor::new(0x00, 0x66, 0xCC)),
        "gradientActiveCaption" => Some(RgbColor::new(0xB9, 0xD1, 0xEA)),
        "gradientInactiveCaption" => Some(RgbColor::new(0xD7, 0xE4, 0xF2)),
        "menuHighlight" => Some(RgbColor::new(0x33, 0x99, 0xFF)),
        _ => None,
    }
}

/// Resolves an OOXML DrawingML `<a:hslClr hue="..." sat="..." lum="..."/>` color.
#[must_use]
pub(crate) fn parse_hsl_clr(el: &OoxmlElement) -> Option<RgbColor> {
    let hue_raw = attr_local_str(el, "hue")?.trim().parse::<i64>().ok()?;
    let sat_raw = attr_local_str(el, "sat").and_then(parse_pct_100k)?;
    let lum_raw = attr_local_str(el, "lum").and_then(parse_pct_100k)?;
    let hue_deg = Angle60k(hue_raw.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32)
        .to_degrees();
    let h = (hue_deg / 360.0).rem_euclid(1.0);
    let s = Percentage1000(sat_raw).to_fraction().clamp(0.0, 1.0);
    let l = Percentage1000(lum_raw).to_fraction().clamp(0.0, 1.0);
    Some(hsl_to_rgb(h, s, l))
}

/// Resolves any ECMA-376 `ST_PresetColorVal` or CSS/VML named color.
#[must_use]
pub(crate) fn parse_preset_color_name(raw: &str) -> Option<RgbColor> {
    let key = raw.trim().to_ascii_lowercase();
    match key.as_str() {
        "aliceblue" => Some(RgbColor::new(0xF0, 0xF8, 0xFF)),
        "antiquewhite" => Some(RgbColor::new(0xFA, 0xEB, 0xD7)),
        "aqua" | "cyan" => Some(RgbColor::new(0x00, 0xFF, 0xFF)),
        "aquamarine" => Some(RgbColor::new(0x7F, 0xFF, 0xD4)),
        "azure" => Some(RgbColor::new(0xF0, 0xFF, 0xFF)),
        "beige" => Some(RgbColor::new(0xF5, 0xF5, 0xDC)),
        "bisque" => Some(RgbColor::new(0xFF, 0xE4, 0xC4)),
        "black" => Some(RgbColor::new(0x00, 0x00, 0x00)),
        "blanchedalmond" => Some(RgbColor::new(0xFF, 0xEB, 0xCD)),
        "blue" => Some(RgbColor::new(0x00, 0x00, 0xFF)),
        "blueviolet" => Some(RgbColor::new(0x8A, 0x2B, 0xE2)),
        "brown" => Some(RgbColor::new(0xA5, 0x2A, 0x2A)),
        "burlywood" => Some(RgbColor::new(0xDE, 0xB8, 0x87)),
        "cadetblue" => Some(RgbColor::new(0x5F, 0x9E, 0xA0)),
        "chartreuse" => Some(RgbColor::new(0x7F, 0xFF, 0x00)),
        "chocolate" => Some(RgbColor::new(0xD2, 0x69, 0x1E)),
        "coral" => Some(RgbColor::new(0xFF, 0x7F, 0x50)),
        "cornflowerblue" => Some(RgbColor::new(0x64, 0x95, 0xED)),
        "cornsilk" => Some(RgbColor::new(0xFF, 0xF8, 0xDC)),
        "crimson" => Some(RgbColor::new(0xDC, 0x14, 0x3C)),
        "darkblue" | "dkblue" => Some(RgbColor::new(0x00, 0x00, 0x8B)),
        "darkcyan" | "dkcyan" => Some(RgbColor::new(0x00, 0x8B, 0x8B)),
        "darkgoldenrod" | "dkgoldenrod" => Some(RgbColor::new(0xB8, 0x86, 0x0B)),
        "darkgray" | "darkgrey" | "dkgray" | "dkgrey" => Some(RgbColor::new(0xA9, 0xA9, 0xA9)),
        "darkgreen" | "dkgreen" => Some(RgbColor::new(0x00, 0x64, 0x00)),
        "darkkhaki" | "dkkhaki" => Some(RgbColor::new(0xBD, 0xB7, 0x6B)),
        "darkmagenta" | "dkmagenta" => Some(RgbColor::new(0x8B, 0x00, 0x8B)),
        "darkolivegreen" | "dkolivegreen" => Some(RgbColor::new(0x55, 0x6B, 0x2F)),
        "darkorange" | "dkorange" => Some(RgbColor::new(0xFF, 0x8C, 0x00)),
        "darkorchid" | "dkorchid" => Some(RgbColor::new(0x99, 0x32, 0xCC)),
        "darkred" | "dkred" => Some(RgbColor::new(0x8B, 0x00, 0x00)),
        "darksalmon" | "dksalmon" => Some(RgbColor::new(0xE9, 0x96, 0x7A)),
        "darkseagreen" | "dkseagreen" => Some(RgbColor::new(0x8F, 0xBC, 0x8F)),
        "darkslateblue" | "dkslateblue" => Some(RgbColor::new(0x48, 0x3D, 0x8B)),
        "darkslategray" | "darkslategrey" | "dkslategray" | "dkslategrey" => {
            Some(RgbColor::new(0x2F, 0x4F, 0x4F))
        }
        "darkturquoise" | "dkturquoise" => Some(RgbColor::new(0x00, 0xCE, 0xD1)),
        "darkviolet" | "dkviolet" => Some(RgbColor::new(0x94, 0x00, 0xD3)),
        "deeppink" => Some(RgbColor::new(0xFF, 0x14, 0x93)),
        "deepskyblue" => Some(RgbColor::new(0x00, 0xBF, 0xFF)),
        "dimgray" | "dimgrey" => Some(RgbColor::new(0x69, 0x69, 0x69)),
        "dodgerblue" => Some(RgbColor::new(0x1E, 0x90, 0xFF)),
        "firebrick" => Some(RgbColor::new(0xB2, 0x22, 0x22)),
        "floralwhite" => Some(RgbColor::new(0xFF, 0xFA, 0xF0)),
        "forestgreen" => Some(RgbColor::new(0x22, 0x8B, 0x22)),
        "fuchsia" | "magenta" => Some(RgbColor::new(0xFF, 0x00, 0xFF)),
        "gainsboro" => Some(RgbColor::new(0xDC, 0xDC, 0xDC)),
        "ghostwhite" => Some(RgbColor::new(0xF8, 0xF8, 0xFF)),
        "gold" => Some(RgbColor::new(0xFF, 0xD7, 0x00)),
        "goldenrod" => Some(RgbColor::new(0xDA, 0xA5, 0x20)),
        "gray" | "grey" => Some(RgbColor::new(0x80, 0x80, 0x80)),
        "green" => Some(RgbColor::new(0x00, 0x80, 0x00)),
        "greenyellow" => Some(RgbColor::new(0xAD, 0xFF, 0x2F)),
        "honeydew" => Some(RgbColor::new(0xF0, 0xFF, 0xF0)),
        "hotpink" => Some(RgbColor::new(0xFF, 0x69, 0xB4)),
        "indianred" => Some(RgbColor::new(0xCD, 0x5C, 0x5C)),
        "indigo" => Some(RgbColor::new(0x4B, 0x00, 0x82)),
        "ivory" => Some(RgbColor::new(0xFF, 0xFF, 0xF0)),
        "khaki" => Some(RgbColor::new(0xF0, 0xE6, 0x8C)),
        "lavender" => Some(RgbColor::new(0xE6, 0xE6, 0xFA)),
        "lavenderblush" => Some(RgbColor::new(0xFF, 0xF0, 0xF5)),
        "lawngreen" => Some(RgbColor::new(0x7C, 0xFC, 0x00)),
        "lemonchiffon" => Some(RgbColor::new(0xFF, 0xFA, 0xCD)),
        _ => parse_preset_color_name_part2(&key),
    }
}

fn parse_preset_color_name_part2(key: &str) -> Option<RgbColor> {
    match key {
        "lightblue" | "ltblue" => Some(RgbColor::new(0xAD, 0xD8, 0xE6)),
        "lightcoral" | "ltcoral" => Some(RgbColor::new(0xF0, 0x80, 0x80)),
        "lightcyan" | "ltcyan" => Some(RgbColor::new(0xE0, 0xFF, 0xFF)),
        "lightgoldenrodyellow" | "ltgoldenrodyellow" => Some(RgbColor::new(0xFA, 0xFA, 0xD2)),
        "lightgray" | "lightgrey" | "ltgray" | "ltgrey" => Some(RgbColor::new(0xD3, 0xD3, 0xD3)),
        "lightgreen" | "ltgreen" => Some(RgbColor::new(0x90, 0xEE, 0x90)),
        "lightpink" | "ltpink" => Some(RgbColor::new(0xFF, 0xB6, 0xC1)),
        "lightsalmon" | "ltsalmon" => Some(RgbColor::new(0xFF, 0xA0, 0x7A)),
        "lightseagreen" | "ltseagreen" => Some(RgbColor::new(0x20, 0xB2, 0xAA)),
        "lightskyblue" | "ltskyblue" => Some(RgbColor::new(0x87, 0xCE, 0xFA)),
        "lightslategray" | "lightslategrey" | "ltslategray" | "ltslategrey" => {
            Some(RgbColor::new(0x77, 0x88, 0x99))
        }
        "lightsteelblue" | "ltsteelblue" => Some(RgbColor::new(0xB0, 0xC4, 0xDE)),
        "lightyellow" | "ltyellow" => Some(RgbColor::new(0xFF, 0xFF, 0xE0)),
        "lime" => Some(RgbColor::new(0x00, 0xFF, 0x00)),
        "limegreen" => Some(RgbColor::new(0x32, 0xCD, 0x32)),
        "linen" => Some(RgbColor::new(0xFA, 0xF0, 0xE6)),
        "maroon" => Some(RgbColor::new(0x80, 0x00, 0x00)),
        "medaquamarine" | "mediumaquamarine" => Some(RgbColor::new(0x66, 0xCD, 0xAA)),
        "medblue" | "mediumblue" => Some(RgbColor::new(0x00, 0x00, 0xCD)),
        "medorchid" | "mediumorchid" => Some(RgbColor::new(0xBA, 0x55, 0xD3)),
        "medpurple" | "mediumpurple" => Some(RgbColor::new(0x93, 0x70, 0xDB)),
        "mediumseagreen" | "medseagreen" => Some(RgbColor::new(0x3C, 0xB3, 0x71)),
        "mediumslateblue" | "medslateblue" => Some(RgbColor::new(0x7B, 0x68, 0xEE)),
        "mediumspringgreen" | "medspringgreen" => Some(RgbColor::new(0x00, 0xFA, 0x9A)),
        "mediumturquoise" | "medturquoise" => Some(RgbColor::new(0x48, 0xD1, 0xCC)),
        "mediumvioletred" | "medvioletred" => Some(RgbColor::new(0xC7, 0x15, 0x85)),
        "midnightblue" => Some(RgbColor::new(0x19, 0x19, 0x70)),
        "mintcream" => Some(RgbColor::new(0xF5, 0xFF, 0xFA)),
        "mistyrose" => Some(RgbColor::new(0xFF, 0xE4, 0xE1)),
        "moccasin" => Some(RgbColor::new(0xFF, 0xE4, 0xB5)),
        "navajowhite" => Some(RgbColor::new(0xFF, 0xDE, 0xAD)),
        "navy" => Some(RgbColor::new(0x00, 0x00, 0x80)),
        "oldlace" => Some(RgbColor::new(0xFD, 0xF5, 0xE6)),
        "olive" => Some(RgbColor::new(0x80, 0x80, 0x00)),
        "olivedrab" => Some(RgbColor::new(0x6B, 0x8E, 0x23)),
        "orange" => Some(RgbColor::new(0xFF, 0xA5, 0x00)),
        "orangered" => Some(RgbColor::new(0xFF, 0x45, 0x00)),
        "orchid" => Some(RgbColor::new(0xDA, 0x70, 0xD6)),
        "palegoldenrod" => Some(RgbColor::new(0xEE, 0xE8, 0xAA)),
        "palegreen" => Some(RgbColor::new(0x98, 0xFB, 0x98)),
        "paleturquoise" => Some(RgbColor::new(0xAF, 0xEE, 0xEE)),
        "palevioletred" => Some(RgbColor::new(0xDB, 0x70, 0x93)),
        "papayawhip" => Some(RgbColor::new(0xFF, 0xEF, 0xD5)),
        "peachpuff" => Some(RgbColor::new(0xFF, 0xDA, 0xB9)),
        "peru" => Some(RgbColor::new(0xCD, 0x85, 0x3F)),
        "pink" => Some(RgbColor::new(0xFF, 0xC0, 0xCB)),
        "plum" => Some(RgbColor::new(0xDD, 0xA0, 0xDD)),
        "powderblue" => Some(RgbColor::new(0xB0, 0xE0, 0xE6)),
        "purple" => Some(RgbColor::new(0x80, 0x00, 0x80)),
        "red" => Some(RgbColor::new(0xFF, 0x00, 0x00)),
        "rosybrown" => Some(RgbColor::new(0xBC, 0x8F, 0x8F)),
        "royalblue" => Some(RgbColor::new(0x41, 0x69, 0xE1)),
        "saddlebrown" => Some(RgbColor::new(0x8B, 0x45, 0x13)),
        "salmon" => Some(RgbColor::new(0xFA, 0x80, 0x72)),
        "sandybrown" => Some(RgbColor::new(0xF4, 0xA4, 0x60)),
        "seagreen" => Some(RgbColor::new(0x2E, 0x8B, 0x57)),
        "seashell" => Some(RgbColor::new(0xFF, 0xF5, 0xEE)),
        "sienna" => Some(RgbColor::new(0xA0, 0x52, 0x2D)),
        "silver" => Some(RgbColor::new(0xC0, 0xC0, 0xC0)),
        "skyblue" => Some(RgbColor::new(0x87, 0xCE, 0xEB)),
        "slateblue" => Some(RgbColor::new(0x6A, 0x5A, 0xCD)),
        "slategray" | "slategrey" => Some(RgbColor::new(0x70, 0x80, 0x90)),
        "snow" => Some(RgbColor::new(0xFF, 0xFA, 0xFA)),
        "springgreen" => Some(RgbColor::new(0x00, 0xFF, 0x7F)),
        "steelblue" => Some(RgbColor::new(0x46, 0x82, 0xB4)),
        "tan" => Some(RgbColor::new(0xD2, 0xB4, 0x8C)),
        "teal" => Some(RgbColor::new(0x00, 0x80, 0x80)),
        "thistle" => Some(RgbColor::new(0xD8, 0xBF, 0xD8)),
        "tomato" => Some(RgbColor::new(0xFF, 0x63, 0x47)),
        "turquoise" => Some(RgbColor::new(0x40, 0xE0, 0xD0)),
        "violet" => Some(RgbColor::new(0xEE, 0x82, 0xEE)),
        "wheat" => Some(RgbColor::new(0xF5, 0xDE, 0xB3)),
        "white" => Some(RgbColor::new(0xFF, 0xFF, 0xFF)),
        "whitesmoke" => Some(RgbColor::new(0xF5, 0xF5, 0xF5)),
        "yellow" => Some(RgbColor::new(0xFF, 0xFF, 0x00)),
        "yellowgreen" => Some(RgbColor::new(0x9A, 0xCD, 0x32)),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ThemeColorSource {
    Srgb(RgbColor),
    Scheme(String),
    #[default]
    Placeholder,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ThemeColorEntry {
    pub source: ThemeColorSource,
    pub mods: Vec<ColorTransformOp>,
}

impl ThemeColorEntry {
    #[must_use]
    pub fn resolve(
        &self,
        theme: &ThemeCatalog,
        ph_color: Option<(RgbColor, f32)>,
    ) -> Option<(RgbColor, f32)> {
        let (base_rgb, base_alpha) = match &self.source {
            ThemeColorSource::Srgb(rgb) => (*rgb, 1.0_f32),
            ThemeColorSource::Scheme(slot) => (theme.resolve_color(slot)?, 1.0_f32),
            ThemeColorSource::Placeholder => ph_color?,
        };
        Some(apply_color_transforms(base_rgb, base_alpha, &self.mods))
    }

    fn update_hash(&self, h: &mut Sha256) {
        match &self.source {
            ThemeColorSource::Srgb(c) => h.update([0, c.r, c.g, c.b]),
            ThemeColorSource::Scheme(s) => {
                h.update([1]);
                h.update((s.len() as u64).to_le_bytes());
                h.update(s.as_bytes());
            }
            ThemeColorSource::Placeholder => h.update([2]),
        }
        h.update((self.mods.len() as u64).to_le_bytes());
        for m in &self.mods {
            let (tag, v) = m.tag_and_val();
            h.update([tag]);
            h.update(v.to_le_bytes());
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeGradStop {
    pub pos_100k: i32,
    pub color: ThemeColorEntry,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ThemeFmtFill {
    #[default]
    None,
    Solid(ThemeColorEntry),
    LinearGrad {
        angle_60k: i32,
        stops: Vec<ThemeGradStop>,
    },
    RadialGrad {
        fill_to_rect_100k: [i32; 4],
        stops: Vec<ThemeGradStop>,
    },
    Pattern {
        preset: String,
        fg: Option<ThemeColorEntry>,
        bg: Option<ThemeColorEntry>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ThemeFmtLine {
    pub width_emu: i64,
    pub cap: u8,
    pub cmpd: u8,
    pub join: u8,
    pub miter_lim_100k: i32,
    pub dash: Option<String>,
    pub custom_dash: Vec<(i32, i32)>,
    pub fill: ThemeFmtFill,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ThemeFmtShadow {
    pub blur_rad_emu: i64,
    pub dist_emu: i64,
    pub dir_60k: i32,
    pub sx_100k: i32,
    pub sy_100k: i32,
    pub kx_60k: i32,
    pub ky_60k: i32,
    pub align: String,
    pub color: ThemeColorEntry,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ThemeFmtEffectStyle {
    pub outer_shadow: Option<ThemeFmtShadow>,
    pub glow: Option<(i64, ThemeColorEntry)>,
    pub soft_edge_emu: i64,
    pub blur_emu: i64,
}

/// Parsed `<a:fmtScheme>` from `word/theme/theme1.xml` (`fillStyleLst`, `lnStyleLst`,
/// `effectStyleLst`, `bgFillStyleLst`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ThemeFormatScheme {
    pub fill_styles: Vec<ThemeFmtFill>,
    pub bg_fill_styles: Vec<ThemeFmtFill>,
    pub line_styles: Vec<ThemeFmtLine>,
    pub effect_styles: Vec<ThemeFmtEffectStyle>,
}

impl ThemeFormatScheme {
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.fill_styles.is_empty()
            && self.bg_fill_styles.is_empty()
            && self.line_styles.is_empty()
            && self.effect_styles.is_empty()
    }

    /// Looks up `<a:fillRef idx="..."/>` (`1..=999` -> `fillStyleLst`, `>=1001` -> `bgFillStyleLst`).
    #[must_use]
    pub fn fill_by_idx(&self, idx: i64) -> Option<&ThemeFmtFill> {
        if (1..=999).contains(&idx) {
            self.fill_styles.get((idx - 1) as usize)
        } else if idx >= 1001 {
            self.bg_fill_styles.get((idx - 1001) as usize)
        } else {
            None
        }
    }

    /// Looks up `<a:lnRef idx="..."/>` (`1..` -> `lnStyleLst[idx - 1]`).
    #[must_use]
    pub fn line_by_idx(&self, idx: i64) -> Option<&ThemeFmtLine> {
        if idx >= 1 {
            self.line_styles.get((idx - 1) as usize)
        } else {
            None
        }
    }

    /// Looks up `<a:effectRef idx="..."/>` (`1..` -> `effectStyleLst[idx - 1]`).
    #[must_use]
    pub fn effect_by_idx(&self, idx: i64) -> Option<&ThemeFmtEffectStyle> {
        if idx >= 1 {
            self.effect_styles.get((idx - 1) as usize)
        } else {
            None
        }
    }

    pub(crate) fn update_hash(&self, h: &mut Sha256) {
        if self.is_empty() {
            return;
        }
        h.update([0xF5]);
        h.update((self.fill_styles.len() as u64).to_le_bytes());
        for f in &self.fill_styles {
            hash_fmt_fill(h, f);
        }
        h.update((self.bg_fill_styles.len() as u64).to_le_bytes());
        for f in &self.bg_fill_styles {
            hash_fmt_fill(h, f);
        }
        h.update((self.line_styles.len() as u64).to_le_bytes());
        for l in &self.line_styles {
            h.update(l.width_emu.to_le_bytes());
            h.update([l.cap, l.cmpd, l.join]);
            h.update(l.miter_lim_100k.to_le_bytes());
            if let Some(d) = &l.dash {
                h.update([1]);
                h.update((d.len() as u64).to_le_bytes());
                h.update(d.as_bytes());
            } else {
                h.update([0]);
            }
            h.update((l.custom_dash.len() as u64).to_le_bytes());
            for (d, sp) in &l.custom_dash {
                h.update(d.to_le_bytes());
                h.update(sp.to_le_bytes());
            }
            hash_fmt_fill(h, &l.fill);
        }
        h.update((self.effect_styles.len() as u64).to_le_bytes());
        for e in &self.effect_styles {
            h.update(e.soft_edge_emu.to_le_bytes());
            h.update(e.blur_emu.to_le_bytes());
            if let Some(sh) = &e.outer_shadow {
                h.update([1]);
                h.update(sh.blur_rad_emu.to_le_bytes());
                h.update(sh.dist_emu.to_le_bytes());
                h.update(sh.dir_60k.to_le_bytes());
                h.update(sh.sx_100k.to_le_bytes());
                h.update(sh.sy_100k.to_le_bytes());
                h.update(sh.kx_60k.to_le_bytes());
                h.update(sh.ky_60k.to_le_bytes());
                h.update((sh.align.len() as u64).to_le_bytes());
                h.update(sh.align.as_bytes());
                sh.color.update_hash(h);
            } else {
                h.update([0]);
            }
            if let Some((rad, col)) = &e.glow {
                h.update([1]);
                h.update(rad.to_le_bytes());
                col.update_hash(h);
            } else {
                h.update([0]);
            }
        }
    }
}

fn hash_fmt_fill(h: &mut Sha256, fill: &ThemeFmtFill) {
    match fill {
        ThemeFmtFill::None => h.update([0]),
        ThemeFmtFill::Solid(c) => {
            h.update([1]);
            c.update_hash(h);
        }
        ThemeFmtFill::LinearGrad { angle_60k, stops } => {
            h.update([2]);
            h.update(angle_60k.to_le_bytes());
            h.update((stops.len() as u64).to_le_bytes());
            for st in stops {
                h.update(st.pos_100k.to_le_bytes());
                st.color.update_hash(h);
            }
        }
        ThemeFmtFill::RadialGrad {
            fill_to_rect_100k,
            stops,
        } => {
            h.update([3]);
            for v in fill_to_rect_100k {
                h.update(v.to_le_bytes());
            }
            h.update((stops.len() as u64).to_le_bytes());
            for st in stops {
                h.update(st.pos_100k.to_le_bytes());
                st.color.update_hash(h);
            }
        }
        ThemeFmtFill::Pattern { preset, fg, bg } => {
            h.update([4]);
            h.update((preset.len() as u64).to_le_bytes());
            h.update(preset.as_bytes());
            if let Some(c) = fg {
                h.update([1]);
                c.update_hash(h);
            } else {
                h.update([0]);
            }
            if let Some(c) = bg {
                h.update([1]);
                c.update_hash(h);
            } else {
                h.update([0]);
            }
        }
    }
}

/// Parses `<a:fmtScheme>` inside `theme_root`.
#[must_use]
pub(crate) fn parse_format_scheme(theme_root: &OoxmlElement) -> ThemeFormatScheme {
    let Some(scheme) = find_first_descendant_local(theme_root, "fmtScheme") else {
        return ThemeFormatScheme::default();
    };
    let mut out = ThemeFormatScheme::default();
    if let Some(lst) = find_local_child(scheme, "fillStyleLst") {
        out.fill_styles = parse_fill_list(lst);
    }
    if let Some(lst) = find_local_child(scheme, "bgFillStyleLst") {
        out.bg_fill_styles = parse_fill_list(lst);
    }
    if let Some(lst) = find_local_child(scheme, "lnStyleLst") {
        out.line_styles = parse_line_list(lst);
    }
    if let Some(lst) = find_local_child(scheme, "effectStyleLst") {
        out.effect_styles = parse_effect_style_list(lst);
    }
    out
}

fn parse_fill_list(lst: &OoxmlElement) -> Vec<ThemeFmtFill> {
    let mut out = Vec::new();
    for ch in &lst.children {
        if out.len() >= MAX_FMT_STYLE_ENTRIES {
            break;
        }
        let Some(el) = ch.as_element() else {
            continue;
        };
        if let Some(f) = parse_fmt_fill_el(el) {
            out.push(f);
        }
    }
    out
}

fn parse_fmt_fill_el(el: &OoxmlElement) -> Option<ThemeFmtFill> {
    match el.local_name.as_ref() {
        "noFill" => Some(ThemeFmtFill::None),
        "solidFill" => parse_color_entry(el).map(ThemeFmtFill::Solid),
        "gradFill" => parse_fmt_grad_fill(el),
        "pattFill" => {
            let preset = attr_local_str(el, "prst").unwrap_or("pct50").to_owned();
            let fg = find_local_child(el, "fgClr").and_then(parse_color_entry);
            let bg = find_local_child(el, "bgClr").and_then(parse_color_entry);
            Some(ThemeFmtFill::Pattern { preset, fg, bg })
        }
        _ => None,
    }
}

fn parse_fmt_grad_fill(gf: &OoxmlElement) -> Option<ThemeFmtFill> {
    let gs_lst = find_local_child(gf, "gsLst")?;
    let mut stops = Vec::new();
    for ch in &gs_lst.children {
        if stops.len() >= MAX_FMT_GRAD_STOPS {
            break;
        }
        let Some(gs) = ch.as_element() else {
            continue;
        };
        if gs.local_name.as_ref() != "gs" {
            continue;
        }
        let pos_100k = attr_local_str(gs, "pos")
            .and_then(parse_pct_100k)
            .unwrap_or(0)
            .clamp(0, 100_000);
        if let Some(color) = parse_color_entry(gs) {
            stops.push(ThemeGradStop { pos_100k, color });
        }
    }
    if stops.is_empty() {
        return None;
    }
    if let Some(path_el) = find_local_child(gf, "path") {
        let rect_arr = find_local_child(path_el, "fillToRect").map_or([50_000; 4], |r| {
            [
                attr_local_str(r, "l").and_then(parse_pct_100k).unwrap_or(50_000),
                attr_local_str(r, "t").and_then(parse_pct_100k).unwrap_or(50_000),
                attr_local_str(r, "r").and_then(parse_pct_100k).unwrap_or(50_000),
                attr_local_str(r, "b").and_then(parse_pct_100k).unwrap_or(50_000),
            ]
        });
        return Some(ThemeFmtFill::RadialGrad {
            fill_to_rect_100k: rect_arr,
            stops,
        });
    }
    let angle_60k = find_local_child(gf, "lin")
        .and_then(|l| attr_local_str(l, "ang"))
        .and_then(|s| s.trim().parse::<i64>().ok())
        .map_or(0, |v| v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32);
    Some(ThemeFmtFill::LinearGrad { angle_60k, stops })
}

fn parse_line_list(lst: &OoxmlElement) -> Vec<ThemeFmtLine> {
    let mut out = Vec::new();
    for ch in &lst.children {
        if out.len() >= MAX_FMT_STYLE_ENTRIES {
            break;
        }
        let Some(ln) = ch.as_element() else {
            continue;
        };
        if ln.local_name.as_ref() != "ln" {
            continue;
        }
        out.push(parse_fmt_line(ln));
    }
    out
}

fn parse_fmt_line(ln: &OoxmlElement) -> ThemeFmtLine {
    let width_emu = attr_local_str(ln, "w")
        .and_then(|s| s.trim().parse::<i64>().ok())
        .unwrap_or(9525)
        .clamp(0, 144 * 12_700);
    let cap = match attr_local_str(ln, "cap").map(str::trim) {
        Some("rnd") => 1,
        Some("sq") => 2,
        _ => 0,
    };
    let cmpd = match attr_local_str(ln, "cmpd").map(str::trim) {
        Some("dbl") => 1,
        Some("thickThin") => 2,
        Some("thinThick") => 3,
        Some("tri") => 4,
        _ => 0,
    };
    let (join, miter_lim_100k) = if find_local_child(ln, "round").is_some() {
        (0, 800_000)
    } else if find_local_child(ln, "bevel").is_some() {
        (1, 800_000)
    } else if let Some(m) = find_local_child(ln, "miter") {
        let lim = attr_local_str(m, "lim")
            .and_then(parse_pct_100k)
            .unwrap_or(800_000)
            .clamp(100_000, 2_000_000);
        (2, lim)
    } else {
        (2, 800_000)
    };
    let dash = find_local_child(ln, "prstDash")
        .and_then(|d| attr_local_str(d, "val"))
        .map(str::to_owned);
    let mut custom_dash = Vec::new();
    if let Some(cd) = find_local_child(ln, "custDash") {
        for ch in &cd.children {
            if custom_dash.len() >= MAX_FMT_CUSTOM_DASH {
                break;
            }
            let Some(ds) = ch.as_element() else {
                continue;
            };
            if ds.local_name.as_ref() != "ds" {
                continue;
            }
            let d = attr_local_str(ds, "d").and_then(parse_pct_100k).unwrap_or(100_000);
            let sp = attr_local_str(ds, "sp").and_then(parse_pct_100k).unwrap_or(100_000);
            custom_dash.push((d.max(0), sp.max(0)));
        }
    }
    let fill = ln
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find_map(|c| parse_fmt_fill_el(c))
        .unwrap_or(ThemeFmtFill::None);
    ThemeFmtLine {
        width_emu,
        cap,
        cmpd,
        join,
        miter_lim_100k,
        dash,
        custom_dash,
        fill,
    }
}

fn parse_effect_style_list(lst: &OoxmlElement) -> Vec<ThemeFmtEffectStyle> {
    let mut out = Vec::new();
    for ch in &lst.children {
        if out.len() >= MAX_FMT_STYLE_ENTRIES {
            break;
        }
        let Some(es) = ch.as_element() else {
            continue;
        };
        if es.local_name.as_ref() != "effectStyle" {
            continue;
        }
        let mut parsed = ThemeFmtEffectStyle::default();
        if let Some(eff_lst) = find_local_child(es, "effectLst") {
            if let Some(sh) = find_local_child(eff_lst, "outerShdw")
                && let Some(color) = parse_color_entry(sh)
            {
                parsed.outer_shadow = Some(parse_fmt_shadow(sh, color));
            }
            if let Some(gl) = find_local_child(eff_lst, "glow")
                && let Some(color) = parse_color_entry(gl)
            {
                let rad = attr_local_str(gl, "rad")
                    .and_then(|s| s.trim().parse::<i64>().ok())
                    .unwrap_or(0)
                    .max(0);
                parsed.glow = Some((rad, color));
            }
            if let Some(se) = find_local_child(eff_lst, "softEdge") {
                parsed.soft_edge_emu = attr_local_str(se, "rad")
                    .and_then(|s| s.trim().parse::<i64>().ok())
                    .unwrap_or(0)
                    .max(0);
            }
            if let Some(bl) = find_local_child(eff_lst, "blur") {
                parsed.blur_emu = attr_local_str(bl, "rad")
                    .and_then(|s| s.trim().parse::<i64>().ok())
                    .unwrap_or(0)
                    .max(0);
            }
        }
        out.push(parsed);
    }
    out
}

fn parse_fmt_shadow(sh: &OoxmlElement, color: ThemeColorEntry) -> ThemeFmtShadow {
    let i64_attr = |k: &str| {
        attr_local_str(sh, k)
            .and_then(|s| s.trim().parse::<i64>().ok())
            .unwrap_or(0)
    };
    let i32_attr = |k: &str, def: i32| {
        attr_local_str(sh, k)
            .and_then(|s| s.trim().parse::<i64>().ok())
            .map_or(def, |v| {
                v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
            })
    };
    let pct_attr = |k: &str, def: i32| {
        attr_local_str(sh, k)
            .and_then(parse_pct_100k)
            .unwrap_or(def)
    };
    ThemeFmtShadow {
        blur_rad_emu: i64_attr("blurRad").max(0),
        dist_emu: i64_attr("dist").max(0),
        dir_60k: i32_attr("dir", 0),
        sx_100k: pct_attr("sx", 100_000),
        sy_100k: pct_attr("sy", 100_000),
        kx_60k: i32_attr("kx", 0),
        ky_60k: i32_attr("ky", 0),
        align: attr_local_str(sh, "algn").unwrap_or("b").to_owned(),
        color,
    }
}

/// Parses any OOXML DrawingML/W14 color child (`srgbClr`, `schemeClr`, `hslClr`, `sysClr`,
/// `prstClr`, `scrgbClr`) together with its ordered child color transforms.
/// Parses a single color node (`srgbClr`, `schemeClr`, `hslClr`, `sysClr`, `prstClr`, `scrgbClr`) with transforms.
pub(crate) fn parse_color_element(el: &OoxmlElement) -> Option<ThemeColorEntry> {
    let source = match el.local_name.as_ref() {
        "srgbClr" => {
            let hex = attr_local_str(el, "val")?.trim().trim_start_matches('#');
            ThemeColorSource::Srgb(RgbColor::from_hex(hex)?)
        }
        "schemeClr" => {
            let val = attr_local_str(el, "val")?.trim();
            if val == "phClr" {
                ThemeColorSource::Placeholder
            } else {
                ThemeColorSource::Scheme(val.to_owned())
            }
        }
        "hslClr" => ThemeColorSource::Srgb(parse_hsl_clr(el)?),
        "sysClr" => {
            let rgb = resolve_sys_color(attr_local_str(el, "val"), attr_local_str(el, "lastClr"))?;
            ThemeColorSource::Srgb(rgb)
        }
        "prstClr" => {
            let rgb = parse_preset_color_name(attr_local_str(el, "val")?)?;
            ThemeColorSource::Srgb(rgb)
        }
        "scrgbClr" => {
            let ch = |k: &str| -> u8 {
                let v = attr_local_str(el, k).and_then(parse_pct_100k).unwrap_or(0);
                (Percentage1000(v).to_fraction().clamp(0.0, 1.0) * 255.0).round() as u8
            };
            ThemeColorSource::Srgb(RgbColor::new(ch("r"), ch("g"), ch("b")))
        }
        _ => return None,
    };
    let mut mods = Vec::new();
    for ch in &el.children {
        if mods.len() >= MAX_COLOR_TRANSFORMS {
            break;
        }
        if let Some(ce) = ch.as_element()
            && let Some(op) = ColorTransformOp::from_element(ce)
        {
            mods.push(op);
        }
    }
    Some(ThemeColorEntry { source, mods })
}

pub(crate) fn parse_color_entry(container: &OoxmlElement) -> Option<ThemeColorEntry> {
    for ch in &container.children {
        if let Some(el) = ch.as_element()
            && let Some(entry) = parse_color_element(el)
        {
            return Some(entry);
        }
    }
    None
}

fn find_local_child<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    el.children.iter().find_map(|c| match c {
        OoxmlNode::Element(ce) if ce.local_name.as_ref() == local => Some(ce.as_ref()),
        _ => None,
    })
}

fn find_first_descendant_local<'a>(root: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    let mut stack = vec![root];
    let mut visited = 0usize;
    while let Some(node) = stack.pop() {
        if visited >= crate::limits::MAX_THEME_SEARCH_NODES {
            break;
        }
        visited += 1;
        if node.local_name.as_ref() == local {
            return Some(node);
        }
        for child in node.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push(ce);
            }
        }
    }
    None
}

fn attr_local_str<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    el.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == local)
        .map(|a| a.value.as_ref())
}
