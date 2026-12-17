use super::*;

/// Parsed `<style:font-face>` declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OdtFontFace {
    /// Logical ODF font face name (`style:name`).
    pub name: String,
    /// Underlying font family name (`svg:font-family`).
    pub font_family: String,
}

/// Underline formatting parsed from `<style:text-properties>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OdtUnderline {
    /// Normalized ODF underline attributes.
    pub spec: OdfUnderlineSpec,
    /// Optional OOXML hex RGB color (`"RRGGBB"`), or `None` when using font color.
    pub color_hex: Option<String>,
}

/// Strikethrough kind parsed from `style:text-line-through-*`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OdtStrike {
    /// Explicitly disabled (`style:text-line-through-style="none"`).
    None,
    /// Single strikethrough (`<w:strike/>`).
    Single,
    /// Double strikethrough (`<w:dstrike/>`).
    Double,
}

/// Vertical baseline alignment (`style:text-position`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OdtVertAlign {
    /// Normal baseline (`"baseline"`).
    Baseline,
    /// Superscript (`"superscript"`).
    Superscript,
    /// Subscript (`"subscript"`).
    Subscript,
}

/// Character background fill (`fo:background-color`) mapped to Word highlight or shading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OdtTextBg {
    /// Explicitly cleared (`"transparent"`).
    None,
    /// Standard Word highlight color name (`<w:highlight w:val="..."/>`).
    Highlight(&'static str),
    /// Arbitrary RGB shading fill (`<w:shd w:val="clear" w:color="auto" w:fill="..."/>`).
    Shading(String),
}

/// Character run properties parsed from `<style:text-properties>`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OdtTextProps {
    /// Logical font name (`style:font-name`).
    pub font_name: Option<String>,
    /// Western font family (`fo:font-family` or resolved from `font_name`).
    pub font_family: Option<String>,
    /// East Asian font family (`style:font-name-asian` / `style:font-family-asian`).
    pub font_family_ea: Option<String>,
    /// Complex-script font family (`style:font-name-complex` / `style:font-family-complex`).
    pub font_family_cs: Option<String>,
    /// Raw `fo:font-size` string retained for `%` chain scaling.
    pub font_size_raw: Option<String>,
    /// Resolved font size in OOXML half-points (`1/2 pt`).
    pub font_size_hp: Option<u32>,
    /// Raw `style:font-size-complex` string.
    pub font_size_cs_raw: Option<String>,
    /// Resolved complex-script font size in OOXML half-points.
    pub font_size_cs_hp: Option<u32>,
    /// Bold toggle (`fo:font-weight`).
    pub bold: Option<bool>,
    /// Complex-script bold toggle (`style:font-weight-complex`).
    pub bold_cs: Option<bool>,
    /// Italic toggle (`fo:font-style`).
    pub italic: Option<bool>,
    /// Complex-script italic toggle (`style:font-style-complex`).
    pub italic_cs: Option<bool>,
    /// Underline styling and optional color.
    pub underline: Option<OdtUnderline>,
    /// Strikethrough styling.
    pub strike: Option<OdtStrike>,
    /// Vertical baseline alignment.
    pub vert_align: Option<OdtVertAlign>,
    /// Foreground text color (`"auto"` or `"RRGGBB"`).
    pub color: Option<String>,
    /// Highlight or background shading.
    pub highlight_or_bg: Option<OdtTextBg>,
    /// All-caps toggle (`fo:text-transform="uppercase"`).
    pub all_caps: Option<bool>,
    /// Small-caps toggle (`fo:font-variant="small-caps"`).
    pub small_caps: Option<bool>,
    /// Letter spacing in twips (`fo:letter-spacing`).
    pub letter_spacing_twips: Option<i32>,
    /// BCP-47 language tag (`fo:language` + `fo:country`).
    pub language: Option<String>,
    /// East Asian BCP-47 language tag.
    pub language_ea: Option<String>,
    /// Complex-script BCP-47 language tag.
    pub language_cs: Option<String>,
    /// Hidden text toggle (`text:display="none"`).
    pub vanish: Option<bool>,
}

impl OdtTextProps {
    /// Returns `true` when no character property is populated.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    /// Applies `overlay` properties onto `self`, resolving `%` font sizes against `self`'s size.
    pub fn merge_from(&mut self, overlay: &Self, fallback_base_hp: u32) {
        self.merge_fonts_and_sizes(overlay, fallback_base_hp);
        self.merge_toggles_and_decor(overlay);
    }

    pub(super) fn merge_fonts_and_sizes(&mut self, overlay: &Self, fallback_base_hp: u32) {
        if let Some(v) = &overlay.font_name {
            self.font_name = Some(v.clone());
        }
        if let Some(v) = &overlay.font_family {
            self.font_family = Some(v.clone());
        }
        if let Some(v) = &overlay.font_family_ea {
            self.font_family_ea = Some(v.clone());
        }
        if let Some(v) = &overlay.font_family_cs {
            self.font_family_cs = Some(v.clone());
        }
        if let Some(raw) = &overlay.font_size_raw {
            let base = self.font_size_hp.unwrap_or(fallback_base_hp);
            if let Some(hp) = resolve_font_size_hp(raw, base) {
                self.font_size_hp = Some(hp);
            }
            self.font_size_raw = Some(raw.clone());
        } else if let Some(hp) = overlay.font_size_hp {
            self.font_size_hp = Some(hp);
        }
        if let Some(raw) = &overlay.font_size_cs_raw {
            let base = self
                .font_size_cs_hp
                .or(self.font_size_hp)
                .unwrap_or(fallback_base_hp);
            if let Some(hp) = resolve_font_size_hp(raw, base) {
                self.font_size_cs_hp = Some(hp);
            }
            self.font_size_cs_raw = Some(raw.clone());
        } else if let Some(hp) = overlay.font_size_cs_hp {
            self.font_size_cs_hp = Some(hp);
        }
    }

    pub(super) fn merge_toggles_and_decor(&mut self, overlay: &Self) {
        macro_rules! take_opt {
            ($field:ident) => {
                if let Some(v) = &overlay.$field {
                    self.$field = Some(v.clone());
                }
            };
        }
        take_opt!(bold);
        take_opt!(bold_cs);
        take_opt!(italic);
        take_opt!(italic_cs);
        take_opt!(underline);
        take_opt!(strike);
        take_opt!(vert_align);
        take_opt!(color);
        take_opt!(highlight_or_bg);
        take_opt!(all_caps);
        take_opt!(small_caps);
        take_opt!(letter_spacing_twips);
        take_opt!(language);
        take_opt!(language_ea);
        take_opt!(language_cs);
        take_opt!(vanish);
    }
}
