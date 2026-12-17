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

mod preset_color_name;
pub(crate) use self::preset_color_name::{
    apply_color_transforms, parse_color_element, parse_color_entry, parse_format_scheme,
    parse_pct_100k, parse_preset_color_name,
};
use self::preset_color_name::{attr_local_str, hash_fmt_fill};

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
