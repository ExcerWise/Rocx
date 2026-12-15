//! OOXML style cascade (`docDefaults` -> table style -> paragraph style `basedOn` chain ->
//! character style -> direct formatting), toggle XOR resolution (ECMA-376 §17.7.3), and
//! `w:tblLook` conditional table formatting.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rocx_contracts::{
    CombineBrackets, DropCapMode, DropCapSpec, EastAsianLayoutSpec, EmphasisMark, FitTextSpec,
    FontVariationCoord, HalfPoints, MAX_VARIATION_AXES, MarkupViewMode, OpenTypeFeatureSettings,
    OpenTypeNumForm, OpenTypeNumSpacing, Twips,
};
use rocx_proof::LanguageTag;
use rocx_store::{
    BorderEdgeName, BorderEdgeWrite, MAX_STYLE_CHAIN_DEPTH, OoxmlElement, OoxmlNode, OoxmlPackage,
    OoxmlProperty, StyleDefinition, StyleKind, TableBorderWrite, TableStyleRegion, XmlNamespace,
    list_styles, read_core_language, read_rpr_opentype, read_rpr_variations, settings_part_id,
    styles_part_id,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::compat::{CompatibilityProfile, CompatibilityRule};
use crate::limits::{
    MAX_BORDER_SPACE_PT, MAX_BORDER_WIDTH_PT, MAX_PARAGRAPH_SPACING_PT, MAX_STYLE_DEFINITIONS,
    MAX_STYLE_ID_LEN, MAX_TABS_PER_LINE,
};
use crate::model::{ShadingPattern, ShadingPatternSpec};
use crate::text_effects::{EffectHashSink, LegacyTextEffects, TextEffectsSpec, parse_w14_text_effects};
use crate::theme::{RgbColor, ThemeCatalog};

const TOGGLE_BIT_B: u16 = 1 << 0;
const TOGGLE_BIT_B_CS: u16 = 1 << 1;
const TOGGLE_BIT_CAPS: u16 = 1 << 2;
const TOGGLE_BIT_EMBOSS: u16 = 1 << 3;
const TOGGLE_BIT_I: u16 = 1 << 4;
const TOGGLE_BIT_I_CS: u16 = 1 << 5;
const TOGGLE_BIT_IMPRINT: u16 = 1 << 6;
const TOGGLE_BIT_OUTLINE: u16 = 1 << 7;
const TOGGLE_BIT_SHADOW: u16 = 1 << 8;
const TOGGLE_BIT_SMALL_CAPS: u16 = 1 << 9;
const TOGGLE_BIT_STRIKE: u16 = 1 << 10;
const TOGGLE_BIT_VANISH: u16 = 1 << 11;

const RUN_FLAG_RTL: u16 = 1 << 0;
const RUN_FLAG_CS: u16 = 1 << 1;
const RUN_FLAG_DOUBLE_STRIKE: u16 = 1 << 2;
const RUN_FLAG_KERNING_ENABLED: u16 = 1 << 3;
const RUN_FLAG_OPTIONAL_LIGATURES: u16 = 1 << 4;
const RUN_FLAG_NO_PROOF: u16 = 1 << 5;
const RUN_FLAG_EAST_ASIAN_AUTHORED: u16 = 1 << 6;
const RUN_FLAG_HAS_LATIN_REF: u16 = 1 << 7;
const RUN_FLAG_CS_LANE_APPLIED: u16 = 1 << 8;
const RUN_FLAG_NO_SNAP_TO_GRID: u16 = 1 << 9;
const RUN_FLAG_WEB_HIDDEN: u16 = 1 << 10;
const RUN_FLAG_SPEC_VANISH: u16 = 1 << 11;
const RUN_EM_SHIFT: u16 = 12;
const RUN_EM_MASK: u16 = 0b111 << RUN_EM_SHIFT;

const PARA_FLAG_KEEP_NEXT: u32 = 1 << 0;
const PARA_FLAG_KEEP_LINES: u32 = 1 << 1;
const PARA_FLAG_WIDOW_CONTROL: u32 = 1 << 2;
const PARA_FLAG_PAGE_BREAK_BEFORE: u32 = 1 << 3;
const PARA_FLAG_CONTEXTUAL_SPACING: u32 = 1 << 4;
const PARA_FLAG_BIDI: u32 = 1 << 5;
const PARA_FLAG_BEFORE_AUTOSPACING: u32 = 1 << 6;
const PARA_FLAG_AFTER_AUTOSPACING: u32 = 1 << 7;
const PARA_FLAG_KINSOKU: u32 = 1 << 8;
const PARA_FLAG_OVERFLOW_PUNCT: u32 = 1 << 9;
const PARA_FLAG_WORD_WRAP: u32 = 1 << 10;
const PARA_FLAG_AUTO_SPACE_DN: u32 = 1 << 11;
const PARA_FLAG_AUTO_SPACE_DE: u32 = 1 << 12;
const PARA_FLAG_SUPPRESS_AUTO_HYPHENS: u32 = 1 << 13;
const PARA_FLAG_MIRROR_INDENTS: u32 = 1 << 14;
const PARA_FLAG_EXPLICIT_JC: u32 = 1 << 15;
const PARA_FLAG_SNAP_TO_GRID: u32 = 1 << 16;
const PARA_FLAG_SUPPRESS_LINE_NUMBERS: u32 = 1 << 17;
const PARA_FLAG_INDENT_LEFT_OVERRIDES_NUM: u32 = 1 << 18;
const PARA_FLAG_INDENT_RIGHT_OVERRIDES_NUM: u32 = 1 << 19;
const PARA_FLAG_INDENT_FIRST_LINE_OVERRIDES_NUM: u32 = 1 << 20;
const PARA_TEXT_DIRECTION_SHIFT: u32 = 21;
const PARA_TEXT_DIRECTION_MASK: u32 = 0b111 << PARA_TEXT_DIRECTION_SHIFT;
const PARA_FLAG_EXPLICIT_TEXT_DIRECTION: u32 = 1 << 24;
const PARA_FLAG_TOP_LINE_PUNCT: u32 = 1 << 25;
const PARA_FLAG_ADJUST_RIGHT_IND: u32 = 1 << 26;

const DEFAULT_TAB_STOP_TWIPS: i32 = 720;
const MAX_KINSOKU_SETTINGS_ENTRIES: usize = 32;
const MAX_KINSOKU_CHARS_LEN: usize = 512;
const AUTO_SPACING_PT: f64 = 14.0;
const LINE_UNIT_DEFAULT_PT: f64 = 12.0;

/// Paragraph horizontal alignment (`ST_Jc`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum ParagraphAlignment {
    #[default]
    Left = 0,
    Center = 1,
    Right = 2,
    Both = 3,
    Distribute = 4,
    LowKashida = 5,
    MediumKashida = 6,
    HighKashida = 7,
    ThaiDistribute = 8,
}

impl ParagraphAlignment {
    fn from_wml(raw: &str) -> Option<Self> {
        match raw {
            "left" | "start" => Some(Self::Left),
            "center" => Some(Self::Center),
            "right" | "end" => Some(Self::Right),
            "both" => Some(Self::Both),
            "distribute" => Some(Self::Distribute),
            "lowKashida" => Some(Self::LowKashida),
            "mediumKashida" => Some(Self::MediumKashida),
            "highKashida" => Some(Self::HighKashida),
            "thaiDistribute" => Some(Self::ThaiDistribute),
            _ => None,
        }
    }
}

/// Vertical alignment of runs with varying heights on a single line (`w:pPr/w:textAlignment`, `ST_TextAlignment`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum ParagraphTextAlignment {
    #[default]
    Auto = 0,
    Top = 1,
    Center = 2,
    Baseline = 3,
    Bottom = 4,
}

impl ParagraphTextAlignment {
    fn from_wml(raw: &str) -> Option<Self> {
        match raw.trim() {
            "auto" => Some(Self::Auto),
            "top" => Some(Self::Top),
            "center" => Some(Self::Center),
            "baseline" => Some(Self::Baseline),
            "bottom" => Some(Self::Bottom),
            _ => None,
        }
    }
}

/// Line spacing rule (`ST_LineSpacingRule`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum LineSpacingRule {
    #[default]
    Auto = 0,
    Exact = 1,
    AtLeast = 2,
}

/// Resolved paragraph line spacing (`w:spacing/@w:line`, `@w:lineRule`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LineSpacing {
    pub rule: LineSpacingRule,
    /// `240`ths of a line for `Auto`; points for `Exact` / `AtLeast`.
    pub value: f64,
}

impl Default for LineSpacing {
    fn default() -> Self {
        Self {
            rule: LineSpacingRule::Auto,
            value: 240.0,
        }
    }
}

/// Run script vertical alignment (`w:vertAlign`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum VerticalAlign {
    #[default]
    Baseline = 0,
    Superscript = 1,
    Subscript = 2,
}

/// Run underline style (`ST_Underline`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum UnderlineStyle {
    #[default]
    None = 0,
    Single = 1,
    Words = 2,
    Double = 3,
    Thick = 4,
    Dotted = 5,
    DottedHeavy = 6,
    Dash = 7,
    DashedHeavy = 8,
    DashLong = 9,
    DashLongHeavy = 10,
    DotDash = 11,
    DashDotHeavy = 12,
    DotDotDash = 13,
    DashDotDotHeavy = 14,
    Wave = 15,
    WavyHeavy = 16,
    WavyDouble = 17,
}

impl UnderlineStyle {
    pub(crate) fn from_wml(raw: &str) -> Self {
        match raw {
            "single" => Self::Single,
            "words" => Self::Words,
            "double" => Self::Double,
            "thick" => Self::Thick,
            "dotted" => Self::Dotted,
            "dottedHeavy" => Self::DottedHeavy,
            "dash" => Self::Dash,
            "dashedHeavy" => Self::DashedHeavy,
            "dashLong" => Self::DashLong,
            "dashLongHeavy" => Self::DashLongHeavy,
            "dotDash" => Self::DotDash,
            "dashDotHeavy" => Self::DashDotHeavy,
            "dotDotDash" => Self::DotDotDash,
            "dashDotDotHeavy" => Self::DashDotDotHeavy,
            "wave" => Self::Wave,
            "wavyHeavy" => Self::WavyHeavy,
            "wavyDouble" => Self::WavyDouble,
            _ => Self::None,
        }
    }
}

/// Highlight color (`ST_HighlightColor`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum HighlightColor {
    #[default]
    None = 0,
    Black = 1,
    Blue = 2,
    Cyan = 3,
    Green = 4,
    Magenta = 5,
    Red = 6,
    Yellow = 7,
    White = 8,
    DarkBlue = 9,
    DarkCyan = 10,
    DarkGreen = 11,
    DarkMagenta = 12,
    DarkRed = 13,
    DarkYellow = 14,
    DarkGray = 15,
    LightGray = 16,
}

impl HighlightColor {
    pub(crate) fn from_wml(raw: &str) -> Self {
        match raw {
            "black" => Self::Black,
            "blue" => Self::Blue,
            "cyan" => Self::Cyan,
            "green" => Self::Green,
            "magenta" => Self::Magenta,
            "red" => Self::Red,
            "yellow" => Self::Yellow,
            "white" => Self::White,
            "darkBlue" => Self::DarkBlue,
            "darkCyan" => Self::DarkCyan,
            "darkGreen" => Self::DarkGreen,
            "darkMagenta" => Self::DarkMagenta,
            "darkRed" => Self::DarkRed,
            "darkYellow" => Self::DarkYellow,
            "darkGray" => Self::DarkGray,
            "lightGray" => Self::LightGray,
            _ => Self::None,
        }
    }

    /// Converts this highlight color into its RGB value, or `None` for [`Self::None`].
    #[must_use]
    pub const fn to_rgb(self) -> Option<RgbColor> {
        match self {
            Self::None => None,
            Self::Black => Some(RgbColor::new(0, 0, 0)),
            Self::Blue => Some(RgbColor::new(0, 0, 255)),
            Self::Cyan => Some(RgbColor::new(0, 255, 255)),
            Self::Green => Some(RgbColor::new(0, 255, 0)),
            Self::Magenta => Some(RgbColor::new(255, 0, 255)),
            Self::Red => Some(RgbColor::new(255, 0, 0)),
            Self::Yellow => Some(RgbColor::new(255, 255, 0)),
            Self::White => Some(RgbColor::new(255, 255, 255)),
            Self::DarkBlue => Some(RgbColor::new(0, 0, 128)),
            Self::DarkCyan => Some(RgbColor::new(0, 128, 128)),
            Self::DarkGreen => Some(RgbColor::new(0, 128, 0)),
            Self::DarkMagenta => Some(RgbColor::new(128, 0, 128)),
            Self::DarkRed => Some(RgbColor::new(128, 0, 0)),
            Self::DarkYellow => Some(RgbColor::new(128, 128, 0)),
            Self::DarkGray => Some(RgbColor::new(128, 128, 128)),
            Self::LightGray => Some(RgbColor::new(192, 192, 192)),
        }
    }
}

/// Tab stop alignment (`ST_TabJc`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum TabStopAlignment {
    #[default]
    Left = 0,
    Center = 1,
    Right = 2,
    Decimal = 3,
    Bar = 4,
    Clear = 5,
    Num = 6,
}

impl TabStopAlignment {
    pub(crate) fn from_wml(raw: &str) -> Option<Self> {
        match raw {
            "left" | "start" => Some(Self::Left),
            "center" => Some(Self::Center),
            "right" | "end" => Some(Self::Right),
            "decimal" => Some(Self::Decimal),
            "bar" => Some(Self::Bar),
            "clear" => Some(Self::Clear),
            "num" => Some(Self::Num),
            _ => None,
        }
    }
}

/// Tab stop leader (`ST_TabTlc`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum TabStopLeader {
    #[default]
    None = 0,
    Dot = 1,
    Hyphen = 2,
    Underscore = 3,
    Heavy = 4,
    MiddleDot = 5,
}

impl TabStopLeader {
    pub(crate) fn from_wml(raw: &str) -> Self {
        match raw {
            "dot" => Self::Dot,
            "hyphen" => Self::Hyphen,
            "underscore" => Self::Underscore,
            "heavy" => Self::Heavy,
            "middleDot" => Self::MiddleDot,
            _ => Self::None,
        }
    }
}

/// Resolved paragraph custom tab stop.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ResolvedTabStop {
    pub position_pt: f64,
    pub alignment: TabStopAlignment,
    pub leader: TabStopLeader,
}

/// Resolved paragraph or character border edge.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedBorderEdge {
    pub val: Arc<str>,
    pub color: Option<RgbColor>,
    pub width_pt: f64,
    pub space_pt: f64,
    pub shadow: bool,
}

/// Resolved six-edge paragraph borders (`w:pBdr`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ResolvedParagraphBorders {
    pub top: Option<ResolvedBorderEdge>,
    pub left: Option<ResolvedBorderEdge>,
    pub bottom: Option<ResolvedBorderEdge>,
    pub right: Option<ResolvedBorderEdge>,
    pub between: Option<ResolvedBorderEdge>,
    pub bar: Option<ResolvedBorderEdge>,
}

/// Out-of-line rare run properties keeping [`ResolvedRunStyle`] within 96 bytes.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RunStyleExtras {
    pub font_family_cs: Option<Arc<str>>,
    pub font_size_cs_pt: Option<f32>,
    pub underline_color: Option<RgbColor>,
    pub lang_east_asia: Option<Arc<str>>,
    pub lang_bidi: Option<Arc<str>>,
    pub border: Option<ResolvedBorderEdge>,
    pub latin_lane_font: Option<Arc<str>>,
    pub latin_lane_font_east_asia: Option<Arc<str>>,
    pub latin_lane_size_pt: Option<f32>,
    pub latin_lane_bold: bool,
    pub latin_lane_italic: bool,
    pub opentype: OpenTypeFeatureSettings,
    pub variations: Option<Arc<[FontVariationCoord]>>,
    pub fit_text: Option<FitTextSpec>,
    pub east_asian_layout: Option<EastAsianLayoutSpec>,
    pub text_effects: Option<Arc<TextEffectsSpec>>,
}

/// Fully cascaded run formatting (`<= 96` bytes on 64-bit).
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedRunStyle {
    pub font_family: Option<Arc<str>>,
    pub font_family_east_asia: Option<Arc<str>>,
    pub lang: Option<Arc<str>>,
    pub font_size_pt: f32,
    pub letter_spacing_pt: f32,
    pub baseline_shift_pt: f32,
    pub kerning_min_pt: f32,
    pub color: Option<RgbColor>,
    pub shading_color: Option<RgbColor>,
    pub shading_pattern: Option<ShadingPatternSpec>,
    pub horizontal_scale_pct: u16,
    toggle_values: u16,
    toggle_forced: u16,
    flags: u16,
    pub underline: UnderlineStyle,
    pub highlight: HighlightColor,
    pub vertical_align: VerticalAlign,
    extras: Option<Arc<RunStyleExtras>>,
}

impl Default for ResolvedRunStyle {
    fn default() -> Self {
        Self {
            font_family: None,
            font_family_east_asia: None,
            lang: None,
            font_size_pt: 10.0,
            letter_spacing_pt: 0.0,
            baseline_shift_pt: 0.0,
            kerning_min_pt: 0.0,
            color: None,
            shading_color: None,
            shading_pattern: None,
            horizontal_scale_pct: 100,
            toggle_values: 0,
            toggle_forced: 0,
            flags: 0,
            underline: UnderlineStyle::None,
            highlight: HighlightColor::None,
            vertical_align: VerticalAlign::Baseline,
            extras: None,
        }
    }
}

impl ResolvedRunStyle {
    #[must_use]
    pub const fn is_bold(&self) -> bool {
        (self.toggle_values & TOGGLE_BIT_B) != 0
    }

    #[must_use]
    pub const fn is_bold_cs(&self) -> bool {
        (self.toggle_values & TOGGLE_BIT_B_CS) != 0
    }

    #[must_use]
    pub const fn is_italic(&self) -> bool {
        (self.toggle_values & TOGGLE_BIT_I) != 0
    }

    pub(crate) const fn set_bold(&mut self, bold: bool) {
        self.toggle_forced |= TOGGLE_BIT_B;
        if bold {
            self.toggle_values |= TOGGLE_BIT_B;
        } else {
            self.toggle_values &= !TOGGLE_BIT_B;
        }
    }

    pub(crate) const fn set_italic(&mut self, italic: bool) {
        self.toggle_forced |= TOGGLE_BIT_I;
        if italic {
            self.toggle_values |= TOGGLE_BIT_I;
        } else {
            self.toggle_values &= !TOGGLE_BIT_I;
        }
    }

    #[must_use]
    pub const fn is_italic_cs(&self) -> bool {
        (self.toggle_values & TOGGLE_BIT_I_CS) != 0
    }

    #[must_use]
    pub const fn is_strike(&self) -> bool {
        (self.toggle_values & TOGGLE_BIT_STRIKE) != 0
    }

    #[must_use]
    pub const fn is_double_strike(&self) -> bool {
        (self.flags & RUN_FLAG_DOUBLE_STRIKE) != 0
    }

    #[must_use]
    pub const fn is_caps(&self) -> bool {
        (self.toggle_values & TOGGLE_BIT_CAPS) != 0
    }

    #[must_use]
    pub const fn is_small_caps(&self) -> bool {
        (self.toggle_values & TOGGLE_BIT_SMALL_CAPS) != 0
    }

    #[must_use]
    pub const fn is_vanish(&self) -> bool {
        (self.toggle_values & TOGGLE_BIT_VANISH) != 0
    }

    #[must_use]
    pub const fn is_emboss(&self) -> bool {
        (self.toggle_values & TOGGLE_BIT_EMBOSS) != 0
    }

    #[must_use]
    pub const fn is_imprint(&self) -> bool {
        (self.toggle_values & TOGGLE_BIT_IMPRINT) != 0
    }

    #[must_use]
    pub const fn is_outline(&self) -> bool {
        (self.toggle_values & TOGGLE_BIT_OUTLINE) != 0
    }

    #[must_use]
    pub const fn is_shadow(&self) -> bool {
        (self.toggle_values & TOGGLE_BIT_SHADOW) != 0
    }

    #[must_use]
    pub const fn is_rtl(&self) -> bool {
        (self.flags & RUN_FLAG_RTL) != 0
    }

    #[must_use]
    pub const fn is_cs(&self) -> bool {
        (self.flags & RUN_FLAG_CS) != 0
    }

    #[must_use]
    pub const fn kerning_enabled(&self) -> bool {
        (self.flags & RUN_FLAG_KERNING_ENABLED) != 0
    }

    #[must_use]
    pub const fn optional_ligatures(&self) -> bool {
        (self.flags & RUN_FLAG_OPTIONAL_LIGATURES) != 0
    }

    #[must_use]
    pub const fn no_proof(&self) -> bool {
        (self.flags & RUN_FLAG_NO_PROOF) != 0
    }

    #[must_use]
    pub const fn east_asian_font_authored(&self) -> bool {
        (self.flags & RUN_FLAG_EAST_ASIAN_AUTHORED) != 0
    }

    #[must_use]
    pub const fn snap_to_grid(&self) -> bool {
        (self.flags & RUN_FLAG_NO_SNAP_TO_GRID) == 0
    }

    #[must_use]
    pub const fn is_web_hidden(&self) -> bool {
        (self.flags & RUN_FLAG_WEB_HIDDEN) != 0
    }

    #[must_use]
    pub const fn is_spec_vanish(&self) -> bool {
        (self.flags & RUN_FLAG_SPEC_VANISH) != 0
    }

    #[must_use]
    pub const fn emphasis_mark(&self) -> EmphasisMark {
        EmphasisMark::from_u8(((self.flags & RUN_EM_MASK) >> RUN_EM_SHIFT) as u8)
    }

    #[must_use]
    pub fn fit_text(&self) -> Option<FitTextSpec> {
        self.extras.as_deref().and_then(|e| e.fit_text)
    }

    #[must_use]
    pub fn east_asian_layout(&self) -> Option<EastAsianLayoutSpec> {
        self.extras.as_deref().and_then(|e| e.east_asian_layout)
    }

    #[must_use]
    pub fn font_family_cs(&self) -> Option<&str> {
        self.extras
            .as_deref()
            .and_then(|e| e.font_family_cs.as_deref())
    }

    #[must_use]
    pub fn font_size_cs_pt(&self) -> f32 {
        self.extras
            .as_deref()
            .and_then(|e| e.font_size_cs_pt)
            .unwrap_or(10.0)
    }

    #[must_use]
    pub fn underline_color(&self) -> Option<RgbColor> {
        self.extras.as_deref().and_then(|e| e.underline_color)
    }

    #[must_use]
    pub fn lang_east_asia(&self) -> Option<&str> {
        self.extras
            .as_deref()
            .and_then(|e| e.lang_east_asia.as_deref())
    }

    #[must_use]
    pub fn lang_bidi(&self) -> Option<&str> {
        self.extras.as_deref().and_then(|e| e.lang_bidi.as_deref())
    }

    #[must_use]
    pub fn border(&self) -> Option<&ResolvedBorderEdge> {
        self.extras.as_deref().and_then(|e| e.border.as_ref())
    }

    #[must_use]
    pub fn opentype(&self) -> OpenTypeFeatureSettings {
        self.extras
            .as_deref()
            .map_or_else(OpenTypeFeatureSettings::default, |e| e.opentype)
    }

    #[must_use]
    pub fn variations(&self) -> Option<&Arc<[FontVariationCoord]>> {
        self.extras.as_deref().and_then(|e| e.variations.as_ref())
    }

    #[must_use]
    pub const fn legacy_effects(&self) -> LegacyTextEffects {
        LegacyTextEffects::from_flags(
            self.is_shadow(),
            self.is_emboss(),
            self.is_imprint(),
            self.is_outline(),
        )
    }

    #[must_use]
    pub fn text_effects(&self) -> Option<&TextEffectsSpec> {
        self.extras
            .as_deref()
            .and_then(|e| e.text_effects.as_deref())
    }

    #[must_use]
    pub fn text_effects_arc(&self) -> Option<Arc<TextEffectsSpec>> {
        self.extras
            .as_deref()
            .and_then(|e| e.text_effects.as_ref().map(Arc::clone))
    }

    pub fn set_opentype(&mut self, opentype: OpenTypeFeatureSettings) {
        let clean = opentype.sanitized();
        if clean.is_default() && self.extras.is_none() {
            return;
        }
        self.extras_mut().opentype = clean;
    }

    pub fn set_variations(&mut self, variations: Option<Arc<[FontVariationCoord]>>) {
        let normalized = variations.filter(|v| !v.is_empty());
        if normalized.is_none() && self.extras.is_none() {
            return;
        }
        self.extras_mut().variations = normalized;
    }

    pub(crate) fn extras_mut(&mut self) -> &mut RunStyleExtras {
        let arc = self
            .extras
            .get_or_insert_with(|| Arc::new(RunStyleExtras::default()));
        Arc::make_mut(arc)
    }
}

/// Fully cascaded paragraph formatting (`<= 256` bytes on 64-bit).
/// Vertical sizing rule for `<w:framePr w:hRule="..."/>` (`ST_HeightRule`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum FrameHeightRule {
    #[default]
    Auto = 0,
    AtLeast = 1,
    Exact = 2,
}

/// Text wrapping behavior around `<w:framePr>` (`ST_Wrap`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum FrameWrap {
    #[default]
    Auto = 0,
    Around = 1,
    NotBeside = 2,
    None = 3,
    Through = 4,
    Tight = 5,
}

/// Horizontal anchor basis for `<w:framePr w:hAnchor="..."/>` (`ST_HAnchor`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum FrameHAnchor {
    #[default]
    Text = 0,
    Margin = 1,
    Page = 2,
}

/// Vertical anchor basis for `<w:framePr w:vAnchor="..."/>` (`ST_VAnchor`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum FrameVAnchor {
    #[default]
    Text = 0,
    Margin = 1,
    Page = 2,
}

/// Horizontal/vertical alignment keyword for `<w:framePr>` (`ST_XAlign`/`ST_YAlign`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FrameAlign {
    Left = 0,
    Center = 1,
    Right = 2,
    Top = 3,
    Bottom = 4,
    Inside = 5,
    Outside = 6,
    Inline = 7,
}

/// Resolved OOXML positioned frame specification (`<w:framePr>` excluding drop caps).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ResolvedFramePr {
    pub width_pt: Option<f64>,
    pub height_pt: Option<f64>,
    pub h_rule: FrameHeightRule,
    pub h_space_pt: f64,
    pub v_space_pt: f64,
    pub wrap: FrameWrap,
    pub h_anchor: FrameHAnchor,
    pub v_anchor: FrameVAnchor,
    pub x_pt: Option<f64>,
    pub x_align: Option<FrameAlign>,
    pub y_pt: Option<f64>,
    pub y_align: Option<FrameAlign>,
    pub lock_anchor: bool,
}

/// Character-unit paragraph indentation overrides in hundredths of a character (`w:pPr/w:ind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CharUnitIndents {
    pub left_chars: Option<i32>,
    pub right_chars: Option<i32>,
    pub first_line_chars: Option<i32>,
    pub hanging_chars: Option<i32>,
}

impl CharUnitIndents {
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.left_chars.is_none()
            && self.right_chars.is_none()
            && self.first_line_chars.is_none()
            && self.hanging_chars.is_none()
    }
}

/// Normalized East Asian kinsoku locale bucket.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CjkLocale {
    #[default]
    Generic,
    JaJp,
    ZhCn,
    ZhTw,
    KoKr,
}

impl CjkLocale {
    #[must_use]
    pub fn from_lang_tag(tag: &str) -> Option<Self> {
        let low = tag.trim().to_ascii_lowercase();
        if low.is_empty() || low == "x-none" {
            return None;
        }
        if low.starts_with("ja") {
            Some(Self::JaJp)
        } else if low.starts_with("ko") {
            Some(Self::KoKr)
        } else if low.starts_with("zh-tw")
            || low.starts_with("zh-hk")
            || low.starts_with("zh-mo")
            || low.starts_with("zh-hant")
        {
            Some(Self::ZhTw)
        } else if low.starts_with("zh") {
            Some(Self::ZhCn)
        } else {
            None
        }
    }
}

/// Custom kinsoku line-breaking overrides parsed from `word/settings.xml`
/// (`w:noLineBreaksBefore`, `w:noLineBreaksAfter`, `w:strictFirstAndLastChars`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct KinsokuSettings {
    pub no_line_breaks_before: Vec<(Option<String>, String)>,
    pub no_line_breaks_after: Vec<(Option<String>, String)>,
    pub strict_first_and_last_chars: bool,
}

impl KinsokuSettings {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.no_line_breaks_before.is_empty()
            && self.no_line_breaks_after.is_empty()
            && !self.strict_first_and_last_chars
    }

    #[must_use]
    pub fn start_forbidden_override(&self, locale: CjkLocale, lang_tag: Option<&str>) -> Option<&str> {
        lookup_kinsoku_list(&self.no_line_breaks_before, locale, lang_tag)
    }

    #[must_use]
    pub fn end_forbidden_override(&self, locale: CjkLocale, lang_tag: Option<&str>) -> Option<&str> {
        lookup_kinsoku_list(&self.no_line_breaks_after, locale, lang_tag)
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
struct ParagraphStyleExtra {
    mark_run_style: Option<ResolvedRunStyle>,
    frame_pr: Option<ResolvedFramePr>,
    char_indents: Option<CharUnitIndents>,
}

/// Resolved OOXML `<w:framePr w:dropCap="..."/>` drop-cap specification.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DropCapLayoutSpec {
    pub mode: DropCapMode,
    pub lines: u8,
    pub distance_pt: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedParagraphStyle {
    pub style_id: Option<Arc<str>>,
    pub alignment: ParagraphAlignment,
    pub text_alignment: ParagraphTextAlignment,
    pub outline_level: Option<u8>,
    pub indent_left_pt: f64,
    pub indent_right_pt: f64,
    pub indent_hanging_pt: f64,
    pub indent_first_line_pt: f64,
    pub space_before_pt: f64,
    pub space_after_pt: f64,
    pub line_spacing: LineSpacing,
    pub shading_color: Option<RgbColor>,
    pub shading_pattern: Option<ShadingPatternSpec>,
    flags: u32,
    pub borders: Option<Arc<ResolvedParagraphBorders>>,
    pub tab_stops: Arc<[ResolvedTabStop]>,
    pub num_id: Option<Arc<str>>,
    pub ilvl: Option<u8>,
    pub default_run_style: ResolvedRunStyle,
    extra: Option<Arc<ParagraphStyleExtra>>,
    pub drop_cap: Option<Arc<DropCapLayoutSpec>>,
}

impl Default for ResolvedParagraphStyle {
    fn default() -> Self {
        Self {
            style_id: None,
            alignment: ParagraphAlignment::Left,
            text_alignment: ParagraphTextAlignment::Auto,
            outline_level: None,
            indent_left_pt: 0.0,
            indent_right_pt: 0.0,
            indent_hanging_pt: 0.0,
            indent_first_line_pt: 0.0,
            space_before_pt: 0.0,
            space_after_pt: 0.0,
            line_spacing: LineSpacing::default(),
            shading_color: None,
            shading_pattern: None,
            flags: PARA_FLAG_WIDOW_CONTROL
                | PARA_FLAG_KINSOKU
                | PARA_FLAG_OVERFLOW_PUNCT
                | PARA_FLAG_WORD_WRAP
                | PARA_FLAG_AUTO_SPACE_DN
                | PARA_FLAG_AUTO_SPACE_DE
                | PARA_FLAG_SNAP_TO_GRID
                | PARA_FLAG_ADJUST_RIGHT_IND,
            borders: None,
            tab_stops: Arc::from([]),
            num_id: None,
            ilvl: None,
            default_run_style: ResolvedRunStyle::default(),
            extra: None,
            drop_cap: None,
        }
    }
}

impl ResolvedParagraphStyle {
    #[must_use]
    pub const fn keep_next(&self) -> bool {
        (self.flags & PARA_FLAG_KEEP_NEXT) != 0
    }

    #[must_use]
    pub const fn keep_lines(&self) -> bool {
        (self.flags & PARA_FLAG_KEEP_LINES) != 0
    }

    #[must_use]
    pub const fn widow_control(&self) -> bool {
        (self.flags & PARA_FLAG_WIDOW_CONTROL) != 0
    }

    #[must_use]
    pub const fn page_break_before(&self) -> bool {
        (self.flags & PARA_FLAG_PAGE_BREAK_BEFORE) != 0
    }

    #[must_use]
    pub const fn contextual_spacing(&self) -> bool {
        (self.flags & PARA_FLAG_CONTEXTUAL_SPACING) != 0
    }

    #[must_use]
    pub const fn bidi(&self) -> bool {
        (self.flags & PARA_FLAG_BIDI) != 0
    }

    #[must_use]
    pub const fn text_direction(&self) -> rocx_fonts::TextDirection {
        rocx_fonts::TextDirection::from_u8(
            ((self.flags & PARA_TEXT_DIRECTION_MASK) >> PARA_TEXT_DIRECTION_SHIFT) as u8,
        )
    }

    #[must_use]
    pub const fn has_explicit_text_direction(&self) -> bool {
        (self.flags & PARA_FLAG_EXPLICIT_TEXT_DIRECTION) != 0
    }

    #[must_use]
    pub const fn kinsoku(&self) -> bool {
        (self.flags & PARA_FLAG_KINSOKU) != 0
    }

    #[must_use]
    pub const fn overflow_punct(&self) -> bool {
        (self.flags & PARA_FLAG_OVERFLOW_PUNCT) != 0
    }

    #[must_use]
    pub const fn word_wrap(&self) -> bool {
        (self.flags & PARA_FLAG_WORD_WRAP) != 0
    }

    #[must_use]
    pub const fn auto_space_dn(&self) -> bool {
        (self.flags & PARA_FLAG_AUTO_SPACE_DN) != 0
    }

    #[must_use]
    pub const fn auto_space_de(&self) -> bool {
        (self.flags & PARA_FLAG_AUTO_SPACE_DE) != 0
    }

    #[must_use]
    pub const fn mirror_indents(&self) -> bool {
        (self.flags & PARA_FLAG_MIRROR_INDENTS) != 0
    }

    #[must_use]
    pub const fn has_explicit_jc(&self) -> bool {
        (self.flags & PARA_FLAG_EXPLICIT_JC) != 0
    }

    #[must_use]
    pub const fn snap_to_grid(&self) -> bool {
        (self.flags & PARA_FLAG_SNAP_TO_GRID) != 0
    }

    #[must_use]
    pub const fn indent_left_overrides_num(&self) -> bool {
        (self.flags & PARA_FLAG_INDENT_LEFT_OVERRIDES_NUM) != 0
    }

    #[must_use]
    pub const fn indent_right_overrides_num(&self) -> bool {
        (self.flags & PARA_FLAG_INDENT_RIGHT_OVERRIDES_NUM) != 0
    }

    #[must_use]
    pub const fn indent_first_line_overrides_num(&self) -> bool {
        (self.flags & PARA_FLAG_INDENT_FIRST_LINE_OVERRIDES_NUM) != 0
    }

    #[must_use]
    pub const fn suppress_line_numbers(&self) -> bool {
        (self.flags & PARA_FLAG_SUPPRESS_LINE_NUMBERS) != 0
    }

    /// Returns `true` when `<w:suppressAutoHyphens/>` suppresses automatic hyphenation for this paragraph.
    #[must_use]
    pub const fn suppress_auto_hyphens(&self) -> bool {
        (self.flags & PARA_FLAG_SUPPRESS_AUTO_HYPHENS) != 0
    }

    /// Returns `true` when `<w:topLinePunct/>` compresses opening punctuation at line start.
    #[must_use]
    pub const fn top_line_punct(&self) -> bool {
        (self.flags & PARA_FLAG_TOP_LINE_PUNCT) != 0
    }

    /// Returns `true` when `<w:adjustRightInd/>` snaps right indent to the document character grid.
    #[must_use]
    pub const fn adjust_right_ind(&self) -> bool {
        (self.flags & PARA_FLAG_ADJUST_RIGHT_IND) != 0
    }

    #[must_use]
    pub fn char_indents(&self) -> Option<CharUnitIndents> {
        self.extra.as_deref().and_then(|e| e.char_indents)
    }

    pub fn apply_char_unit_indents(&mut self, char_unit_pt: f64) {
        let Some(ci) = self.char_indents() else {
            return;
        };
        let unit = char_unit_pt.max(1.0);
        if let Some(lc) = ci.left_chars {
            self.indent_left_pt = clamp_signed_pt((f64::from(lc) / 100.0) * unit);
        }
        if let Some(rc) = ci.right_chars {
            self.indent_right_pt = clamp_signed_pt((f64::from(rc) / 100.0) * unit);
        }
        if let Some(hc) = ci.hanging_chars {
            self.indent_hanging_pt = clamp_pt((f64::from(hc) / 100.0) * unit);
        }
        if let Some(fc) = ci.first_line_chars {
            self.indent_first_line_pt = clamp_signed_pt((f64::from(fc) / 100.0) * unit);
        }
    }

    #[must_use]
    pub fn mark_run_style(&self) -> &ResolvedRunStyle {
        self.extra
            .as_deref()
            .and_then(|e| e.mark_run_style.as_ref())
            .unwrap_or(&self.default_run_style)
    }

    #[must_use]
    pub fn has_spec_vanish_mark(&self) -> bool {
        self.mark_run_style().is_spec_vanish()
    }

    #[must_use]
    pub fn frame_pr(&self) -> Option<&ResolvedFramePr> {
        self.extra.as_deref().and_then(|e| e.frame_pr.as_ref())
    }

    fn set_frame_pr(&mut self, frame: Option<ResolvedFramePr>) {
        match (&mut self.extra, frame) {
            (Some(arc), f) => {
                let extra = Arc::make_mut(arc);
                extra.frame_pr = f;
                if extra.mark_run_style.is_none()
                    && extra.frame_pr.is_none()
                    && extra.char_indents.is_none()
                {
                    self.extra = None;
                }
            }
            (None, Some(f)) => {
                self.extra = Some(Arc::new(ParagraphStyleExtra {
                    mark_run_style: None,
                    frame_pr: Some(f),
                    char_indents: None,
                }));
            }
            (None, None) => {}
        }
    }
}

/// Bitflags from `w:tblPr/w:tblLook` controlling conditional table style formatting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct TableLookFlags {
    pub first_row: bool,
    pub last_row: bool,
    pub first_col: bool,
    pub last_col: bool,
    pub no_h_band: bool,
    pub no_v_band: bool,
}

impl TableLookFlags {
    /// Parses `w:tblLook` attributes (`firstRow`, `lastRow`, `firstColumn`, `lastColumn`,
    /// `noHBand`, `noVBand`) and legacy hex `w:val` bitflags (`0x0020..=0x0400`).
    #[must_use]
    pub fn from_element(elem: &OoxmlElement) -> Self {
        let mut flags = Self::default();
        if let Some(raw_val) = elem.wml_attr("val")
            && let Ok(mask) = u16::from_str_radix(raw_val.trim(), 16)
        {
            flags.first_row = (mask & 0x0020) != 0;
            flags.last_row = (mask & 0x0040) != 0;
            flags.first_col = (mask & 0x0080) != 0;
            flags.last_col = (mask & 0x0100) != 0;
            flags.no_h_band = (mask & 0x0200) != 0;
            flags.no_v_band = (mask & 0x0400) != 0;
        }
        apply_tbl_look_attr(elem, "firstRow", &mut flags.first_row);
        apply_tbl_look_attr(elem, "lastRow", &mut flags.last_row);
        apply_tbl_look_attr(elem, "firstColumn", &mut flags.first_col);
        apply_tbl_look_attr(elem, "firstCol", &mut flags.first_col);
        apply_tbl_look_attr(elem, "lastColumn", &mut flags.last_col);
        apply_tbl_look_attr(elem, "lastCol", &mut flags.last_col);
        apply_tbl_look_attr(elem, "noHBand", &mut flags.no_h_band);
        apply_tbl_look_attr(elem, "noVBand", &mut flags.no_v_band);
        flags
    }
}

fn apply_tbl_look_attr(elem: &OoxmlElement, name: &str, target: &mut bool) {
    if let Some(raw) = elem.wml_attr(name) {
        *target = !matches!(raw, "0" | "false" | "off");
    }
}

/// Table cell position and style context supplied when cascading cell paragraphs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableCellStyleContext<'a> {
    pub table_style_id: Option<&'a str>,
    pub tbl_look: TableLookFlags,
    pub row_index: usize,
    pub row_count: usize,
    pub col_index: usize,
    pub col_count: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct PartialMarginsPt {
    pub(crate) top: Option<f64>,
    pub(crate) left: Option<f64>,
    pub(crate) bottom: Option<f64>,
    pub(crate) right: Option<f64>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct StyleTableMargins {
    pub(crate) tbl_cell_mar: PartialMarginsPt,
    pub(crate) tc_mar: PartialMarginsPt,
    pub(crate) cond_tc_mar: Vec<(TableStyleRegion, PartialMarginsPt)>,
}

#[derive(Debug, Clone)]
struct StyleEntry {
    def: StyleDefinition,
    style_id_arc: Arc<str>,
    tabs: Vec<TabEdit>,
    num_id: Option<String>,
    ilvl: Option<u8>,
    table_margins: StyleTableMargins,
    r_pr_opentype: OpenTypeFeatureSettings,
    r_pr_variations: Vec<FontVariationCoord>,
    r_pr_text_effects: Option<Arc<TextEffectsSpec>>,
    cond_r_pr_typo: Vec<(
        TableStyleRegion,
        OpenTypeFeatureSettings,
        Vec<FontVariationCoord>,
    )>,
    cond_r_pr_effects: Vec<(TableStyleRegion, Arc<TextEffectsSpec>)>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct TabEdit {
    pub(crate) position_twips: i32,
    pub(crate) alignment: TabStopAlignment,
    pub(crate) leader: TabStopLeader,
}

#[derive(Debug, Clone, Default)]
struct DocDefaults {
    p_pr: Vec<OoxmlProperty>,
    p_borders: Vec<BorderEdgeWrite>,
    tabs: Vec<TabEdit>,
    r_pr: Vec<OoxmlProperty>,
    opentype: OpenTypeFeatureSettings,
    variations: Vec<FontVariationCoord>,
    text_effects: Option<Arc<TextEffectsSpec>>,
}

/// Indexed, immutable document style cascade built once per package revision.
#[derive(Debug, Clone)]
pub struct StyleCascade {
    theme: ThemeCatalog,
    compat: CompatibilityProfile,
    doc_defaults: DocDefaults,
    styles: BTreeMap<String, StyleEntry>,
    default_paragraph_style_id: Option<String>,
    default_character_style_id: Option<String>,
    default_table_style_id: Option<String>,
    default_tab_stop_pt: f64,
    kinsoku_settings: KinsokuSettings,
    theme_east_asia_lang: Option<String>,
    default_ea_font_size_pt: f64,
    cache_token: [u8; 32],
}

impl StyleCascade {
    /// Builds a [`StyleCascade`] from `pkg`, `theme`, and `compat`.
    #[must_use]
    pub fn from_package(
        pkg: &OoxmlPackage,
        theme: &ThemeCatalog,
        compat: &CompatibilityProfile,
    ) -> Self {
        let styles_root = styles_part_id(pkg)
            .and_then(|id| pkg.part(&id))
            .map(|p| p.root.as_ref());
        let settings_root = settings_part_id(pkg)
            .and_then(|id| pkg.part(&id))
            .map(|p| p.root.as_ref());

        let doc_defaults = styles_root
            .map(|root| parse_doc_defaults(root, theme))
            .unwrap_or_default();
        let raw_defs = list_styles(pkg);
        let style_extras = styles_root
            .map(|root| collect_style_xml_extras(root, theme))
            .unwrap_or_default();

        let mut styles = BTreeMap::new();
        let mut default_p: Option<String> = None;
        let mut default_c: Option<String> = None;
        let mut default_t: Option<String> = None;

        for def in raw_defs.into_iter().take(MAX_STYLE_DEFINITIONS) {
            if !is_valid_style_id(&def.style_id) {
                continue;
            }
            update_default_style_id(
                def.kind,
                &def.style_id,
                def.is_default,
                &mut default_p,
                &mut default_c,
                &mut default_t,
            );
            let extra = style_extras.get(&def.style_id);
            let tabs = extra.map(|e| e.tabs.clone()).unwrap_or_default();
            let num_id = extra.and_then(|e| e.num_id.clone());
            let ilvl = extra.and_then(|e| e.ilvl);
            let table_margins = extra.map(|e| e.table_margins.clone()).unwrap_or_default();
            let r_pr_opentype =
                extra.map_or_else(OpenTypeFeatureSettings::default, |e| e.r_pr_opentype);
            let r_pr_variations = extra.map(|e| e.r_pr_variations.clone()).unwrap_or_default();
            let r_pr_text_effects = extra.and_then(|e| e.r_pr_text_effects.clone());
            let cond_r_pr_typo = extra.map(|e| e.cond_r_pr_typo.clone()).unwrap_or_default();
            let cond_r_pr_effects = extra.map(|e| e.cond_r_pr_effects.clone()).unwrap_or_default();
            let style_id_arc: Arc<str> = Arc::from(def.style_id.as_str());
            styles.insert(
                def.style_id.clone(),
                StyleEntry {
                    def,
                    style_id_arc,
                    tabs,
                    num_id,
                    ilvl,
                    table_margins,
                    r_pr_opentype,
                    r_pr_variations,
                    r_pr_text_effects,
                    cond_r_pr_typo,
                    cond_r_pr_effects,
                },
            );
        }

        let default_tab_stop_pt = parse_default_tab_stop_pt(settings_root);
        let kinsoku_settings = parse_kinsoku_settings(settings_root);
        let theme_east_asia_lang = parse_theme_east_asia_lang(settings_root);
        let mut cascade = Self {
            theme: theme.clone(),
            compat: *compat,
            doc_defaults,
            styles,
            default_paragraph_style_id: default_p,
            default_character_style_id: default_c,
            default_table_style_id: default_t,
            default_tab_stop_pt,
            kinsoku_settings,
            theme_east_asia_lang,
            default_ea_font_size_pt: 10.0,
            cache_token: [0u8; 32],
        };
        let default_style_id = cascade.default_paragraph_style_id.clone();
        cascade.default_ea_font_size_pt = f64::from(
            cascade
                .resolve_paragraph(default_style_id.as_deref(), None, None)
                .default_run_style
                .font_size_pt
                .max(1.0),
        );
        cascade.cache_token = cascade.compute_cache_token();
        cascade
    }

    /// Deterministic 256-bit digest covering styles, theme, and compatibility rules.
    #[must_use]
    pub const fn cache_token(&self) -> [u8; 32] {
        self.cache_token
    }

    /// Default tab interval in points (`w:defaultTabStop`, default 36.0 pt).
    #[must_use]
    pub const fn default_tab_stop_pt(&self) -> f64 {
        self.default_tab_stop_pt
    }

    /// Custom kinsoku line-breaking overrides from `word/settings.xml`.
    #[must_use]
    pub const fn kinsoku_settings(&self) -> &KinsokuSettings {
        &self.kinsoku_settings
    }

    /// Document default East Asian language tag from `w:themeFontLang/@w:eastAsia`.
    #[must_use]
    pub fn default_east_asia_lang(&self) -> Option<&str> {
        self.theme_east_asia_lang.as_deref()
    }

    /// Default East Asian font size (in points) from the default paragraph style / `docDefaults`.
    #[must_use]
    pub const fn default_ea_font_size_pt(&self) -> f64 {
        self.default_ea_font_size_pt
    }

    pub(crate) const fn theme(&self) -> &ThemeCatalog {
        &self.theme
    }

    pub(crate) fn table_style_chain_entries(
        &self,
        style_id: Option<&str>,
    ) -> Vec<(&StyleDefinition, &StyleTableMargins)> {
        self.table_style_chain(style_id)
            .into_iter()
            .map(|e| (&e.def, &e.table_margins))
            .collect()
    }

    /// Resolves the `w:numId` associated with `style_id` via its `basedOn` chain.
    #[must_use]
    pub fn style_num_id(&self, style_id: &str) -> Option<&str> {
        let mut current = Some(style_id);
        let mut visited = BTreeSet::new();
        while let Some(id) = current {
            if visited.len() >= MAX_STYLE_CHAIN_DEPTH || !visited.insert(id) {
                break;
            }
            let entry = self.styles.get(id)?;
            if let Some(num_id) = entry.num_id.as_deref() {
                return Some(num_id);
            }
            current = entry.def.based_on.as_deref();
        }
        None
    }

    /// Returns the direct `basedOn` parent style ID for `style_id`, if present.
    #[must_use]
    pub fn style_based_on(&self, style_id: &str) -> Option<&str> {
        self.styles
            .get(style_id)
            .and_then(|e| e.def.based_on.as_deref())
    }

    /// Resolves a paragraph's cascaded properties and inherited content/mark run styles.
    #[must_use]
    pub fn resolve_paragraph(
        &self,
        p_style_id: Option<&str>,
        direct_p_pr: Option<&OoxmlElement>,
        table_ctx: Option<&TableCellStyleContext<'_>>,
    ) -> ResolvedParagraphStyle {
        self.resolve_paragraph_for_markup_mode(
            p_style_id,
            direct_p_pr,
            table_ctx,
            MarkupViewMode::NoMarkup,
        )
    }

    /// Resolves a paragraph's cascaded properties for the requested [`MarkupViewMode`].
    #[must_use]
    pub fn resolve_paragraph_for_markup_mode(
        &self,
        p_style_id: Option<&str>,
        direct_p_pr: Option<&OoxmlElement>,
        table_ctx: Option<&TableCellStyleContext<'_>>,
        mode: MarkupViewMode,
    ) -> ResolvedParagraphStyle {
        let regions = table_ctx.map(active_table_regions);
        self.resolve_paragraph_with_regions_for_mode(
            p_style_id,
            direct_p_pr,
            table_ctx.and_then(|c| c.table_style_id),
            regions.as_deref(),
            mode,
        )
    }

    pub(crate) fn resolve_paragraph_with_regions_for_mode(
        &self,
        p_style_id: Option<&str>,
        direct_p_pr: Option<&OoxmlElement>,
        table_style_id: Option<&str>,
        regions: Option<&[TableStyleRegion]>,
        mode: MarkupViewMode,
    ) -> ResolvedParagraphStyle {
        let has_ppr_change = mode == MarkupViewMode::Original
            && direct_p_pr.is_some_and(|el| last_wml_child(el, "pPrChange").is_some());
        let effective_p_pr = effective_p_pr_for_mode(direct_p_pr, mode);
        let style_hint = if has_ppr_change { None } else { p_style_id };
        let direct_p_props = effective_p_pr
            .map(|el| extract_simple_wml_props(el, &["pBdr", "tabs", "pPrChange", "cnfStyle"]))
            .unwrap_or_default();
        let explicit_style_id = style_hint
            .filter(|id| is_valid_style_id(id))
            .or_else(|| style_id_from_props(&direct_p_props, "pStyle"));
        let p_chain = self.paragraph_chain(explicit_style_id);

        let merged_regions = regions.map(|regs| {
            effective_p_pr
                .and_then(|p| find_wml_child(p, "cnfStyle"))
                .map_or_else(
                    || regs.to_vec(),
                    |cnf| merge_cnf_style_regions(regs, cnf),
                )
        });
        let table_layers = merged_regions
            .as_deref()
            .map(|regs| self.collect_table_cell_layers_for_regions(table_style_id, regs));
        let strict_table = self
            .compat
            .applies(CompatibilityRule::StrictTableStyleHierarchy);
        let table_has_sz = table_layers
            .as_ref()
            .is_some_and(|layers| props_have_positive_sz(&layers.r_pr, "sz"));
        let table_has_sz_cs = table_layers
            .as_ref()
            .is_some_and(|layers| props_have_positive_sz(&layers.r_pr, "szCs"));

        let mut p_acc = ParagraphAccumulator::new(
            &self.theme,
            ParagraphCompatFlags {
                allow_contextual_spacing: self
                    .compat
                    .applies(CompatibilityRule::ContextualSpacingCollapse),
                fixed_paragraph_spacing: self
                    .compat
                    .applies(CompatibilityRule::FixedParagraphSpacing),
            },
        );
        p_acc.apply_doc_defaults(&self.doc_defaults);
        if let Some(ref tbl) = table_layers {
            p_acc.apply_table_layers(tbl);
        }
        for entry in &p_chain {
            let is_default_para = self.default_paragraph_style_id.as_deref()
                == Some(entry.def.style_id.as_str())
                && table_layers.is_some()
                && !strict_table;
            p_acc.apply_style_entry(entry, is_default_para);
        }
        if let Some(direct) = effective_p_pr {
            p_acc.apply_direct_element(direct, &direct_p_props);
        }

        let resolved_style_id = p_chain
            .last()
            .map(|e| Arc::clone(&e.style_id_arc))
            .or_else(|| explicit_style_id.map(Arc::from));

        let default_run_style = self.resolve_paragraph_content_run(
            table_layers.as_ref(),
            &p_chain,
            LegacyTableFilter {
                enabled: table_layers.is_some() && !strict_table,
                drop_sz: table_has_sz,
                drop_sz_cs: table_has_sz_cs,
            },
        );

        let mark_run_style = effective_p_pr
            .and_then(|ppr| find_wml_child(ppr, "rPr"))
            .filter(|rpr| !rpr.children.is_empty())
            .map(|mark_rpr| {
                Arc::new(self.resolve_run_for_markup_mode(
                    &default_run_style,
                    None,
                    Some(mark_rpr),
                    mode,
                ))
            });

        p_acc.finish(resolved_style_id, default_run_style, mark_run_style)
    }

    /// Resolves a run's formatting over `inherited_run`, applying an optional character style
    /// (`r_style_id` or `w:rPr/w:rStyle`) and direct `w:rPr` properties.
    #[must_use]
    pub fn resolve_run(
        &self,
        inherited_run: &ResolvedRunStyle,
        r_style_id: Option<&str>,
        direct_r_pr: Option<&OoxmlElement>,
    ) -> ResolvedRunStyle {
        self.resolve_run_for_markup_mode(
            inherited_run,
            r_style_id,
            direct_r_pr,
            MarkupViewMode::NoMarkup,
        )
    }

    /// Resolves a run's formatting for the requested [`MarkupViewMode`].
    #[must_use]
    pub fn resolve_run_for_markup_mode(
        &self,
        inherited_run: &ResolvedRunStyle,
        r_style_id: Option<&str>,
        direct_r_pr: Option<&OoxmlElement>,
        mode: MarkupViewMode,
    ) -> ResolvedRunStyle {
        let has_rpr_change = mode == MarkupViewMode::Original
            && direct_r_pr.is_some_and(|el| last_wml_child(el, "rPrChange").is_some());
        let effective_r_pr = effective_r_pr_for_mode(direct_r_pr, mode);
        let style_hint = if has_rpr_change { None } else { r_style_id };
        let direct_props = effective_r_pr
            .map(|el| extract_simple_wml_props(el, &["rPrChange"]))
            .unwrap_or_default();
        self.resolve_run_with_props_and_element(
            inherited_run,
            style_hint,
            &direct_props,
            effective_r_pr,
        )
    }

    /// Resolves a run's formatting over `inherited_run` using pre-extracted direct [`OoxmlProperty`] values.
    #[must_use]
    pub fn resolve_run_with_props(
        &self,
        inherited_run: &ResolvedRunStyle,
        r_style_id: Option<&str>,
        direct_props: &[OoxmlProperty],
    ) -> ResolvedRunStyle {
        self.resolve_run_with_props_and_element(inherited_run, r_style_id, direct_props, None)
    }

    fn resolve_run_with_props_and_element(
        &self,
        inherited_run: &ResolvedRunStyle,
        r_style_id: Option<&str>,
        direct_props: &[OoxmlProperty],
        effective_r_pr: Option<&OoxmlElement>,
    ) -> ResolvedRunStyle {
        let explicit_r_style = r_style_id
            .filter(|id| is_valid_style_id(id))
            .or_else(|| style_id_from_props(direct_props, "rStyle"));
        let char_chain = explicit_r_style
            .map(|id| self.style_chain(id, StyleKind::Character))
            .unwrap_or_default();

        let mut acc = RunAccumulator::from_inherited(inherited_run);
        for entry in char_chain {
            if self.default_character_style_id.as_deref() == Some(entry.def.style_id.as_str()) {
                continue;
            }
            if !entry.def.r_pr.is_empty() {
                acc.apply_level(&entry.def.r_pr, ToggleRole::Xor, &self.theme);
            }
            acc.apply_typography(entry.r_pr_opentype, &entry.r_pr_variations);
            if let Some(fx) = &entry.r_pr_text_effects {
                acc.apply_text_effects(fx);
            }
        }
        if !direct_props.is_empty() {
            acc.apply_level(direct_props, ToggleRole::Direct, &self.theme);
        }
        if let Some(rpr) = effective_r_pr {
            acc.apply_r_pr_element(rpr, &self.theme);
        }
        acc.finish(&self.theme)
    }

    /// Returns an application-default run style (before `docDefaults`) or `docDefaults` run style.
    #[must_use]
    pub fn doc_defaults_run_style(&self) -> ResolvedRunStyle {
        let mut acc =
            RunAccumulator::new(self.compat.applies(CompatibilityRule::OptionalLigatures));
        acc.apply_level(&self.doc_defaults.r_pr, ToggleRole::Defaults, &self.theme);
        acc.apply_typography(self.doc_defaults.opentype, &self.doc_defaults.variations);
        if let Some(fx) = &self.doc_defaults.text_effects {
            acc.apply_text_effects(fx);
        }
        acc.finish(&self.theme)
    }

    /// Resolves the `LineNumber` character style when defined, starting from 9pt `#666666` fallback.
    #[must_use]
    pub fn resolve_line_number_character_style(&self) -> Option<ResolvedRunStyle> {
        let chain = self.style_chain("LineNumber", StyleKind::Character);
        if chain.is_empty() {
            return None;
        }
        let mut base = self.doc_defaults_run_style();
        base.font_size_pt = 9.0;
        base.color = Some(RgbColor::new(0x66, 0x66, 0x66));
        Some(self.resolve_run(&base, Some("LineNumber"), None))
    }

    fn resolve_paragraph_content_run(
        &self,
        table_layers: Option<&TableCellLayers>,
        p_chain: &[&StyleEntry],
        legacy_filter: LegacyTableFilter,
    ) -> ResolvedRunStyle {
        let mut acc =
            RunAccumulator::new(self.compat.applies(CompatibilityRule::OptionalLigatures));
        acc.apply_level(&self.doc_defaults.r_pr, ToggleRole::Defaults, &self.theme);
        acc.apply_typography(self.doc_defaults.opentype, &self.doc_defaults.variations);
        if let Some(fx) = &self.doc_defaults.text_effects {
            acc.apply_text_effects(fx);
        }
        if let Some(tbl) = table_layers {
            for layer in &tbl.run_layers {
                if !layer.r_pr.is_empty() {
                    acc.apply_level(&layer.r_pr, ToggleRole::Xor, &self.theme);
                }
                acc.apply_typography(layer.opentype, &layer.variations);
                if let Some(fx) = &layer.text_effects {
                    acc.apply_text_effects(fx);
                }
            }
        }
        for entry in p_chain {
            let is_default_para =
                self.default_paragraph_style_id.as_deref() == Some(entry.def.style_id.as_str());
            if legacy_filter.enabled && is_default_para {
                let filtered: Vec<OoxmlProperty> = entry
                    .def
                    .r_pr
                    .iter()
                    .filter(|prop| !should_drop_legacy_default_run_prop(prop, legacy_filter))
                    .cloned()
                    .collect();
                if !filtered.is_empty() {
                    acc.apply_level(&filtered, ToggleRole::Xor, &self.theme);
                }
            } else if !entry.def.r_pr.is_empty() {
                acc.apply_level(&entry.def.r_pr, ToggleRole::Xor, &self.theme);
            }
            acc.apply_typography(entry.r_pr_opentype, &entry.r_pr_variations);
            if let Some(fx) = &entry.r_pr_text_effects {
                acc.apply_text_effects(fx);
            }
        }
        acc.finish(&self.theme)
    }

    fn paragraph_chain(&self, style_id: Option<&str>) -> Vec<&StyleEntry> {
        if let Some(id) = style_id {
            let chain = self.style_chain(id, StyleKind::Paragraph);
            if !chain.is_empty() {
                return chain;
            }
        }
        if let Some(default_id) = self.default_paragraph_style_id.as_deref() {
            return self.style_chain(default_id, StyleKind::Paragraph);
        }
        Vec::new()
    }

    fn style_chain(&self, style_id: &str, expected_kind: StyleKind) -> Vec<&StyleEntry> {
        let Some(tip) = self.styles.get(style_id) else {
            return Vec::new();
        };
        if tip.def.kind != expected_kind {
            return Vec::new();
        }
        let mut tip_first = Vec::new();
        let mut visited = BTreeSet::new();
        let mut current = Some(style_id);
        while let Some(id) = current {
            if tip_first.len() >= MAX_STYLE_CHAIN_DEPTH || !visited.insert(id) {
                break;
            }
            let Some(entry) = self.styles.get(id) else {
                break;
            };
            if entry.def.kind != expected_kind {
                break;
            }
            tip_first.push(entry);
            current = entry.def.based_on.as_deref();
        }
        tip_first.reverse();
        tip_first
    }

    fn collect_table_cell_layers_for_regions(
        &self,
        table_style_id: Option<&str>,
        regions: &[TableStyleRegion],
    ) -> TableCellLayers {
        let chain = self.table_style_chain(table_style_id);
        let mut layers = TableCellLayers::default();
        if chain.is_empty() {
            return layers;
        }
        for entry in &chain {
            layers.p_pr.extend(entry.def.p_pr.iter().cloned());
            layers.p_borders.extend(entry.def.p_borders.iter().cloned());
            layers.r_pr.extend(entry.def.r_pr.iter().cloned());
            layers.run_layers.push(TableRunLayer {
                r_pr: entry.def.r_pr.clone(),
                opentype: entry.r_pr_opentype,
                variations: entry.r_pr_variations.clone(),
                text_effects: entry.r_pr_text_effects.clone(),
            });
        }
        for &region in regions {
            for entry in &chain {
                for cond in &entry.def.tbl_style_pr {
                    if cond.region == region {
                        layers.p_pr.extend(cond.p_pr.iter().cloned());
                        layers.r_pr.extend(cond.r_pr.iter().cloned());
                        let (ot, vars) = entry
                            .cond_r_pr_typo
                            .iter()
                            .find(|(r, _, _)| *r == region)
                            .map_or_else(
                                || (OpenTypeFeatureSettings::default(), Vec::new()),
                                |(_, o, v)| (*o, v.clone()),
                            );
                        let fx = entry
                            .cond_r_pr_effects
                            .iter()
                            .find(|(r, _)| *r == region)
                            .map(|(_, f)| Arc::clone(f));
                        layers.run_layers.push(TableRunLayer {
                            r_pr: cond.r_pr.clone(),
                            opentype: ot,
                            variations: vars,
                            text_effects: fx,
                        });
                    }
                }
            }
        }
        layers
    }

    fn table_style_chain(&self, style_id: Option<&str>) -> Vec<&StyleEntry> {
        if let Some(id) = style_id
            && is_valid_style_id(id)
        {
            let chain = self.style_chain(id, StyleKind::Table);
            if !chain.is_empty() {
                return chain;
            }
        }
        if let Some(default_id) = self.default_table_style_id.as_deref() {
            return self.style_chain(default_id, StyleKind::Table);
        }
        Vec::new()
    }

    fn compute_cache_token(&self) -> [u8; 32] {
        let mut hasher = Sha256::new();
        self.theme.update_hash(&mut hasher);
        hasher.update([
            u8::from(self.compat.applies(CompatibilityRule::OptionalLigatures)),
            u8::from(
                self.compat
                    .applies(CompatibilityRule::StrictTableStyleHierarchy),
            ),
            u8::from(
                self.compat
                    .applies(CompatibilityRule::FixedParagraphSpacing),
            ),
            u8::from(
                self.compat
                    .applies(CompatibilityRule::IgnoreIndentAsNumberingTabStop),
            ),
            u8::from(
                self.compat
                    .applies(CompatibilityRule::AdjustLineHeightInTable),
            ),
            u8::from(
                self.compat
                    .applies(CompatibilityRule::PreserveExactLineBaseline),
            ),
            u8::from(
                self.compat
                    .applies(CompatibilityRule::ContextualSpacingCollapse),
            ),
        ]);
        hasher.update(self.default_tab_stop_pt.to_bits().to_le_bytes());
        hash_opt_str(&mut hasher, self.default_paragraph_style_id.as_deref());
        hash_opt_str(&mut hasher, self.default_character_style_id.as_deref());
        hash_opt_str(&mut hasher, self.default_table_style_id.as_deref());
        hash_doc_defaults(&mut hasher, &self.doc_defaults);
        hasher.update((self.styles.len() as u64).to_le_bytes());
        for (id, entry) in &self.styles {
            hash_style_entry(&mut hasher, id, entry);
        }
        if !self.kinsoku_settings.is_empty() {
            hash_kinsoku_settings(&mut hasher, &self.kinsoku_settings);
        }
        if let Some(ref ea_lang) = self.theme_east_asia_lang {
            hasher.update([1]);
            hash_opt_str(&mut hasher, Some(ea_lang.as_str()));
        }
        hasher.finalize().into()
    }
}

#[derive(Debug, Clone, Copy)]
struct LegacyTableFilter {
    enabled: bool,
    drop_sz: bool,
    drop_sz_cs: bool,
}

#[derive(Debug, Default)]
struct TableRunLayer {
    r_pr: Vec<OoxmlProperty>,
    opentype: OpenTypeFeatureSettings,
    variations: Vec<FontVariationCoord>,
    text_effects: Option<Arc<TextEffectsSpec>>,
}

#[derive(Debug, Default)]
struct TableCellLayers {
    p_pr: Vec<OoxmlProperty>,
    p_borders: Vec<BorderEdgeWrite>,
    r_pr: Vec<OoxmlProperty>,
    run_layers: Vec<TableRunLayer>,
}

#[derive(Debug, Default)]
struct StyleXmlExtras {
    tabs: Vec<TabEdit>,
    num_id: Option<String>,
    ilvl: Option<u8>,
    table_margins: StyleTableMargins,
    r_pr_opentype: OpenTypeFeatureSettings,
    r_pr_variations: Vec<FontVariationCoord>,
    r_pr_text_effects: Option<Arc<TextEffectsSpec>>,
    cond_r_pr_typo: Vec<(
        TableStyleRegion,
        OpenTypeFeatureSettings,
        Vec<FontVariationCoord>,
    )>,
    cond_r_pr_effects: Vec<(TableStyleRegion, Arc<TextEffectsSpec>)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToggleRole {
    Defaults,
    Xor,
    Direct,
}

struct RunAccumulator {
    style: ResolvedRunStyle,
    font_family_cs: Option<Arc<str>>,
    font_size_cs_pt: Option<f32>,
    underline_color: Option<RgbColor>,
    lang_east_asia: Option<Arc<str>>,
    lang_bidi: Option<Arc<str>>,
    border: Option<ResolvedBorderEdge>,
    opentype: OpenTypeFeatureSettings,
    variations: Option<Arc<[FontVariationCoord]>>,
    fit_text: Option<FitTextSpec>,
    east_asian_layout: Option<EastAsianLayoutSpec>,
    text_effects: Option<Arc<TextEffectsSpec>>,
}

impl RunAccumulator {
    fn new(optional_ligatures: bool) -> Self {
        let mut style = ResolvedRunStyle::default();
        if optional_ligatures {
            style.flags |= RUN_FLAG_OPTIONAL_LIGATURES;
        }
        Self {
            style,
            font_family_cs: None,
            font_size_cs_pt: None,
            underline_color: None,
            lang_east_asia: None,
            lang_bidi: None,
            border: None,
            opentype: OpenTypeFeatureSettings::default(),
            variations: None,
            fit_text: None,
            east_asian_layout: None,
            text_effects: None,
        }
    }

    fn from_inherited(inherited: &ResolvedRunStyle) -> Self {
        let mut style = inherited.clone();
        if (style.flags & RUN_FLAG_CS_LANE_APPLIED) != 0 {
            restore_latin_lane(&mut style);
        }
        let extras = style.extras.as_deref();
        let font_family_cs = extras.and_then(|e| e.font_family_cs.clone());
        let font_size_cs_pt = extras.and_then(|e| e.font_size_cs_pt);
        let underline_color = extras.and_then(|e| e.underline_color);
        let lang_east_asia = extras.and_then(|e| e.lang_east_asia.clone());
        let lang_bidi = extras.and_then(|e| e.lang_bidi.clone());
        let border = extras.and_then(|e| e.border.clone());
        let opentype = extras.map_or_else(OpenTypeFeatureSettings::default, |e| e.opentype);
        let variations = extras.and_then(|e| e.variations.clone());
        let fit_text = extras.and_then(|e| e.fit_text);
        let east_asian_layout = extras.and_then(|e| e.east_asian_layout);
        let text_effects = extras.and_then(|e| e.text_effects.clone());
        Self {
            style,
            font_family_cs,
            font_size_cs_pt,
            underline_color,
            lang_east_asia,
            lang_bidi,
            border,
            opentype,
            variations,
            fit_text,
            east_asian_layout,
            text_effects,
        }
    }

    fn apply_r_pr_element(&mut self, rpr: &OoxmlElement, theme: &ThemeCatalog) {
        let ot = read_rpr_opentype(rpr);
        let vars = read_rpr_variations(rpr);
        self.apply_typography(ot, &vars);
        if let Some(fx) = parse_w14_text_effects(rpr, theme) {
            self.apply_text_effects(&fx);
        }
    }

    fn apply_text_effects(&mut self, higher: &TextEffectsSpec) {
        if higher.is_empty() {
            return;
        }
        match &mut self.text_effects {
            None => self.text_effects = Some(Arc::new(higher.clone())),
            Some(arc) => Arc::make_mut(arc).merge_from(higher),
        }
    }

    fn clear_text_fill(&mut self) {
        if let Some(arc) = &mut self.text_effects
            && arc.text_fill.is_some()
        {
            let mut_fx = Arc::make_mut(arc);
            mut_fx.text_fill = None;
            if mut_fx.is_empty() {
                self.text_effects = None;
            }
        }
    }

    fn apply_typography(&mut self, ot: OpenTypeFeatureSettings, vars: &[FontVariationCoord]) {
        if let Some(lig) = ot.ligatures {
            self.opentype.ligatures = Some(lig);
        }
        if ot.num_form != OpenTypeNumForm::Default {
            self.opentype.num_form = ot.num_form;
        }
        if ot.num_spacing != OpenTypeNumSpacing::Default {
            self.opentype.num_spacing = ot.num_spacing;
        }
        if let Some(calt) = ot.contextual_alternates {
            self.opentype.contextual_alternates = Some(calt);
        }
        let sets = ot.masked_stylistic_sets();
        if sets != 0 {
            self.opentype.stylistic_sets = sets;
        }
        if !vars.is_empty() {
            let mut merged: Vec<FontVariationCoord> = self
                .variations
                .as_deref()
                .map_or_else(Vec::new, <[FontVariationCoord]>::to_vec);
            for coord in vars {
                if let Some(existing) = merged.iter_mut().find(|c| c.tag == coord.tag) {
                    existing.value = coord.value;
                } else if merged.len() < MAX_VARIATION_AXES {
                    merged.push(*coord);
                }
            }
            self.variations = (!merged.is_empty()).then(|| Arc::from(merged));
        }
    }

    fn apply_level(&mut self, props: &[OoxmlProperty], role: ToggleRole, theme: &ThemeCatalog) {
        let mut level_toggles: [Option<bool>; 12] = [None; 12];
        for prop in props {
            if let Some(toggle_idx) = toggle_index(&prop.local_name) {
                level_toggles[toggle_idx] = Some(on_off_prop(prop));
                continue;
            }
            self.apply_non_toggle_prop(prop, theme);
        }
        self.apply_toggles(&level_toggles, role);
    }

    fn apply_non_toggle_prop(&mut self, prop: &OoxmlProperty, theme: &ThemeCatalog) {
        match prop.local_name.as_str() {
            "rFonts" => self.apply_r_fonts(prop, theme),
            "sz" => {
                if let Some(hp) = parse_positive_u32_attr(prop, "val") {
                    self.style.font_size_pt = HalfPoints(hp).to_points().value() as f32;
                }
            }
            "szCs" => {
                if let Some(hp) = parse_positive_u32_attr(prop, "val") {
                    self.font_size_cs_pt = Some(HalfPoints(hp).to_points().value() as f32);
                }
            }
            "color" => {
                self.style.color = resolve_wml_color_attr(prop, theme);
                self.clear_text_fill();
            }
            _ => self.apply_secondary_run_prop(prop, theme),
        }
    }

    fn apply_secondary_run_prop(&mut self, prop: &OoxmlProperty, theme: &ThemeCatalog) {
        match prop.local_name.as_str() {
            "u" => {
                let variant = prop
                    .attributes
                    .get("val")
                    .map(|v| UnderlineStyle::from_wml(v))
                    .unwrap_or(self.style.underline);
                if variant == UnderlineStyle::None || !on_off_prop(prop) {
                    self.style.underline = UnderlineStyle::None;
                    self.underline_color = None;
                } else {
                    self.style.underline = variant;
                    self.underline_color = prop
                        .attributes
                        .get("themeColor")
                        .and_then(|tc| {
                            theme.resolve_color_with_modifiers(
                                tc,
                                prop.attributes.get("themeTint").map(String::as_str),
                                prop.attributes.get("themeShade").map(String::as_str),
                            )
                        })
                        .or_else(|| {
                            prop.attributes
                                .get("color")
                                .and_then(|c| RgbColor::from_hex(c))
                        });
                }
            }
            "dstrike" => set_flag(
                &mut self.style.flags,
                RUN_FLAG_DOUBLE_STRIKE,
                on_off_prop(prop),
            ),
            "highlight" => {
                let val = prop.attributes.get("val").map(String::as_str).unwrap_or("");
                self.style.highlight = HighlightColor::from_wml(val);
            }
            "shd" => {
                let (color, pattern) = resolve_shading_full(&prop.attributes, Some(theme));
                self.style.shading_color = color;
                self.style.shading_pattern = pattern;
            }
            "vertAlign" => match prop.attributes.get("val").map(String::as_str) {
                Some("superscript") => self.style.vertical_align = VerticalAlign::Superscript,
                Some("subscript") => self.style.vertical_align = VerticalAlign::Subscript,
                Some("baseline") => self.style.vertical_align = VerticalAlign::Baseline,
                _ => {}
            },
            "position" => {
                if let Some(hp) = parse_signed_i32_attr(prop, "val") {
                    self.style.baseline_shift_pt = (f64::from(hp) / 2.0) as f32;
                }
            }
            "spacing" => {
                if let Some(tw) = parse_signed_i32_attr(prop, "val")
                    && tw.abs() <= 9_999_999
                {
                    self.style.letter_spacing_pt = Twips(tw).to_points().value() as f32;
                }
            }
            "w" => {
                if let Some(pct) = parse_positive_u32_attr(prop, "val")
                    && pct <= 600
                {
                    self.style.horizontal_scale_pct = pct as u16;
                }
            }
            "kern" => {
                if let Some(hp) = parse_nonneg_u32_attr(prop, "val") {
                    self.style.kerning_min_pt = HalfPoints(hp).to_points().value() as f32;
                    set_flag(&mut self.style.flags, RUN_FLAG_KERNING_ENABLED, hp > 0);
                }
            }
            "rtl" => set_flag(&mut self.style.flags, RUN_FLAG_RTL, on_off_prop(prop)),
            "cs" => set_flag(&mut self.style.flags, RUN_FLAG_CS, on_off_prop(prop)),
            "noProof" => set_flag(&mut self.style.flags, RUN_FLAG_NO_PROOF, on_off_prop(prop)),
            "snapToGrid" => {
                set_flag(
                    &mut self.style.flags,
                    RUN_FLAG_NO_SNAP_TO_GRID,
                    !on_off_prop(prop),
                );
            }
            "lang" => {
                if let Some(v) = prop.attributes.get("val") {
                    self.style.lang = Some(Arc::from(v.as_str()));
                }
                if let Some(v) = prop.attributes.get("eastAsia") {
                    self.lang_east_asia = Some(Arc::from(v.as_str()));
                }
                if let Some(v) = prop.attributes.get("bidi") {
                    self.lang_bidi = Some(Arc::from(v.as_str()));
                }
            }
            "bdr" => {
                self.border = parse_border_from_map(&prop.attributes, Some(theme));
            }
            "webHidden" => {
                set_flag(&mut self.style.flags, RUN_FLAG_WEB_HIDDEN, on_off_prop(prop));
            }
            "specVanish" => {
                set_flag(&mut self.style.flags, RUN_FLAG_SPEC_VANISH, on_off_prop(prop));
            }
            "em" => {
                if let Some(mark) = prop
                    .attributes
                    .get("val")
                    .and_then(|v| EmphasisMark::from_wml(v))
                {
                    self.style.flags = (self.style.flags & !RUN_EM_MASK)
                        | ((u16::from(mark as u8)) << RUN_EM_SHIFT);
                }
            }
            "fitText" => {
                self.fit_text = parse_fit_text_prop(prop);
            }
            "eastAsianLayout" => {
                self.east_asian_layout = Some(parse_east_asian_layout_prop(prop));
            }
            _ => {}
        }
    }

    fn apply_r_fonts(&mut self, prop: &OoxmlProperty, theme: &ThemeCatalog) {
        let attrs = &prop.attributes;
        if attrs.contains_key("ascii")
            || attrs.contains_key("hAnsi")
            || attrs.contains_key("asciiTheme")
            || attrs.contains_key("hAnsiTheme")
        {
            self.style.flags |= RUN_FLAG_HAS_LATIN_REF;
        }
        let latin = resolve_font_slot(
            attrs.get("asciiTheme").map(String::as_str),
            attrs.get("ascii").map(String::as_str),
            theme,
        )
        .or_else(|| {
            resolve_font_slot(
                attrs.get("hAnsiTheme").map(String::as_str),
                attrs.get("hAnsi").map(String::as_str),
                theme,
            )
        });
        if let Some(name) = latin {
            self.style.font_family = Some(Arc::from(name));
        } else if attrs.contains_key("asciiTheme") || attrs.contains_key("hAnsiTheme") {
            let is_bidi_theme = [attrs.get("asciiTheme"), attrs.get("hAnsiTheme")]
                .into_iter()
                .flatten()
                .any(|tok| matches!(tok.as_str(), "minorBidi" | "majorBidi" | "+mn-cs" | "+mj-cs"));
            self.style.font_family = if is_bidi_theme {
                Some(Arc::from("Times New Roman"))
            } else {
                None
            };
        }
        if let Some(ea) = resolve_font_slot(
            attrs.get("eastAsiaTheme").map(String::as_str),
            attrs.get("eastAsia").map(String::as_str),
            theme,
        ) {
            self.style.font_family_east_asia = Some(Arc::from(ea));
            self.style.flags |= RUN_FLAG_EAST_ASIAN_AUTHORED;
        }
        if let Some(cs) = resolve_font_slot(
            attrs.get("cstheme").map(String::as_str),
            attrs.get("cs").map(String::as_str),
            theme,
        ) {
            self.font_family_cs = Some(Arc::from(cs));
        }
    }

    fn apply_toggles(&mut self, level_toggles: &[Option<bool>; 12], role: ToggleRole) {
        for (idx, maybe_on) in level_toggles.iter().enumerate() {
            let Some(on) = *maybe_on else {
                continue;
            };
            let bit = 1u16 << idx;
            match role {
                ToggleRole::Direct => {
                    set_flag(&mut self.style.toggle_values, bit, on);
                    self.style.toggle_forced &= !bit;
                }
                ToggleRole::Defaults => {
                    set_flag(&mut self.style.toggle_values, bit, on);
                    set_flag(&mut self.style.toggle_forced, bit, on);
                }
                ToggleRole::Xor => {
                    if !on {
                        self.style.toggle_values &= !bit;
                        self.style.toggle_forced &= !bit;
                    } else if (self.style.toggle_forced & bit) != 0 {
                        self.style.toggle_values |= bit;
                    } else {
                        self.style.toggle_values ^= bit;
                    }
                }
            }
        }
    }

    fn finish(mut self, theme: &ThemeCatalog) -> ResolvedRunStyle {
        // Note: re-resolve theme font references cleanly against `theme`.
        if let Some(ref fam) = self.style.font_family
            && let Some(resolved) = theme.resolve_font(fam)
        {
            self.style.font_family = Some(Arc::from(resolved));
        } else if (self.style.flags & RUN_FLAG_HAS_LATIN_REF) == 0
            && self.style.font_family.is_none()
            && let Some(minor) = theme.resolve_font("minorHAnsi")
        {
            self.style.font_family = Some(Arc::from(minor));
        }

        if let Some(ref ea) = self.style.font_family_east_asia
            && let Some(resolved) = theme.resolve_font(ea)
        {
            self.style.font_family_east_asia = Some(Arc::from(resolved));
        } else if self.style.font_family_east_asia.is_none()
            && let Some(minor_ea) = theme.resolve_font("minorEastAsia")
        {
            self.style.font_family_east_asia = Some(Arc::from(minor_ea));
        }

        if let Some(ref cs) = self.font_family_cs
            && let Some(resolved) = theme.resolve_font(cs)
        {
            self.font_family_cs = Some(Arc::from(resolved));
        }

        let has_extras = self.font_family_cs.is_some()
            || self.font_size_cs_pt.is_some()
            || self.underline_color.is_some()
            || self.lang_east_asia.is_some()
            || self.lang_bidi.is_some()
            || self.border.is_some()
            || !self.opentype.is_default()
            || self.variations.is_some()
            || self.fit_text.is_some()
            || self.east_asian_layout.is_some()
            || self.text_effects.is_some();

        if has_extras {
            let ex = self.style.extras_mut();
            ex.font_family_cs = self.font_family_cs;
            ex.font_size_cs_pt = self.font_size_cs_pt;
            ex.underline_color = self.underline_color;
            ex.lang_east_asia = self.lang_east_asia;
            ex.lang_bidi = self.lang_bidi;
            ex.border = self.border;
            ex.opentype = self.opentype;
            ex.variations = self.variations;
            ex.fit_text = self.fit_text;
            ex.east_asian_layout = self.east_asian_layout;
            ex.text_effects = self.text_effects;
        }

        if self.style.is_rtl() || self.style.is_cs() {
            apply_cs_lane(&mut self.style);
        }

        self.style
    }
}

fn restore_latin_lane(style: &mut ResolvedRunStyle) {
    style.flags &= !RUN_FLAG_CS_LANE_APPLIED;
    if let Some(ex) = style.extras.as_mut() {
        let ex_mut = Arc::make_mut(ex);
        style.font_family = ex_mut.latin_lane_font.take();
        style.font_family_east_asia = ex_mut.latin_lane_font_east_asia.take();
        if let Some(sz) = ex_mut.latin_lane_size_pt.take() {
            style.font_size_pt = sz;
        }
        set_flag(
            &mut style.toggle_values,
            TOGGLE_BIT_B,
            ex_mut.latin_lane_bold,
        );
        set_flag(
            &mut style.toggle_values,
            TOGGLE_BIT_I,
            ex_mut.latin_lane_italic,
        );
        ex_mut.latin_lane_bold = false;
        ex_mut.latin_lane_italic = false;
    }
}

fn apply_cs_lane(style: &mut ResolvedRunStyle) {
    let latin_font = style.font_family.clone();
    let latin_ea_font = style.font_family_east_asia.clone();
    let latin_size = style.font_size_pt;
    let latin_bold = style.is_bold();
    let latin_italic = style.is_italic();

    let cs_font: Arc<str> = style
        .font_family_cs()
        .map(Arc::from)
        .unwrap_or_else(|| Arc::from("Times New Roman"));
    let cs_size = style.font_size_cs_pt();
    let cs_bold = style.is_bold_cs();
    let cs_italic = style.is_italic_cs();

    let ex = style.extras_mut();
    ex.latin_lane_font = latin_font;
    ex.latin_lane_font_east_asia = latin_ea_font;
    ex.latin_lane_size_pt = Some(latin_size);
    ex.latin_lane_bold = latin_bold;
    ex.latin_lane_italic = latin_italic;

    style.font_family = Some(cs_font.clone());
    style.font_family_east_asia = Some(cs_font);
    style.font_size_pt = cs_size;
    set_flag(&mut style.toggle_values, TOGGLE_BIT_B, cs_bold);
    set_flag(&mut style.toggle_values, TOGGLE_BIT_I, cs_italic);
    style.flags |= RUN_FLAG_CS_LANE_APPLIED;
}

#[derive(Debug, Clone, Copy)]
struct ParagraphCompatFlags {
    allow_contextual_spacing: bool,
    fixed_paragraph_spacing: bool,
}

struct ParagraphAccumulator<'a> {
    theme: &'a ThemeCatalog,
    allow_contextual_spacing: bool,
    fixed_paragraph_spacing: bool,
    style: ResolvedParagraphStyle,
    before_lines: Option<i32>,
    after_lines: Option<i32>,
    line_twips: Option<i32>,
    line_rule: Option<LineSpacingRule>,
    borders: ResolvedParagraphBorders,
    has_any_border: bool,
    tabs_by_pos: BTreeMap<i32, ResolvedTabStop>,
    has_num_pr: bool,
    char_indents: CharUnitIndents,
}

impl<'a> ParagraphAccumulator<'a> {
    fn new(theme: &'a ThemeCatalog, compat_flags: ParagraphCompatFlags) -> Self {
        Self {
            theme,
            allow_contextual_spacing: compat_flags.allow_contextual_spacing,
            fixed_paragraph_spacing: compat_flags.fixed_paragraph_spacing,
            style: ResolvedParagraphStyle::default(),
            before_lines: None,
            after_lines: None,
            line_twips: None,
            line_rule: None,
            borders: ResolvedParagraphBorders::default(),
            has_any_border: false,
            tabs_by_pos: BTreeMap::new(),
            has_num_pr: false,
            char_indents: CharUnitIndents::default(),
        }
    }

    fn apply_doc_defaults(&mut self, defaults: &DocDefaults) {
        self.apply_props(&defaults.p_pr, false);
        self.apply_border_writes(&defaults.p_borders);
        self.apply_tabs(&defaults.tabs);
    }

    fn apply_table_layers(&mut self, layers: &TableCellLayers) {
        self.apply_props(&layers.p_pr, false);
        self.apply_border_writes(&layers.p_borders);
    }

    fn clear_num_indent_overrides(&mut self) {
        self.style.flags &= !(PARA_FLAG_INDENT_LEFT_OVERRIDES_NUM
            | PARA_FLAG_INDENT_RIGHT_OVERRIDES_NUM
            | PARA_FLAG_INDENT_FIRST_LINE_OVERRIDES_NUM);
    }

    fn suppress_numbering(&mut self) {
        self.style.num_id = None;
        self.style.ilvl = None;
        self.has_num_pr = false;
        self.style.indent_left_pt = 0.0;
        self.style.indent_first_line_pt = 0.0;
        self.style.indent_hanging_pt = 0.0;
        self.char_indents.left_chars = None;
        self.char_indents.first_line_chars = None;
        self.char_indents.hanging_chars = None;
        self.style.flags &= !(PARA_FLAG_INDENT_LEFT_OVERRIDES_NUM
            | PARA_FLAG_INDENT_FIRST_LINE_OVERRIDES_NUM);
    }

    fn apply_style_entry(&mut self, entry: &StyleEntry, filter_legacy_default: bool) {
        if let Some(ref num_id) = entry.num_id {
            if num_id == "0" {
                self.suppress_numbering();
            } else {
                self.style.num_id = Some(Arc::from(num_id.as_str()));
                self.style.ilvl = Some(entry.ilvl.unwrap_or(0));
                self.has_num_pr = true;
                self.clear_num_indent_overrides();
            }
        } else if let Some(ilvl) = entry.ilvl
            && self.has_num_pr
        {
            self.style.ilvl = Some(ilvl);
            self.clear_num_indent_overrides();
        }
        self.apply_props(&entry.def.p_pr, filter_legacy_default);
        self.apply_border_writes(&entry.def.p_borders);
        self.apply_tabs(&entry.tabs);
    }

    fn apply_direct_element(&mut self, direct_p_pr: &OoxmlElement, props: &[OoxmlProperty]) {
        if let Some(num_pr) = find_wml_child(direct_p_pr, "numPr") {
            let (num_id, ilvl) = parse_num_pr_element(num_pr);
            if let Some(id) = num_id {
                if id == "0" {
                    self.suppress_numbering();
                } else {
                    self.style.num_id = Some(Arc::from(id.as_str()));
                    self.style.ilvl = Some(ilvl.unwrap_or(0));
                    self.has_num_pr = true;
                    self.clear_num_indent_overrides();
                }
            } else if let Some(level) = ilvl
                && self.has_num_pr
            {
                self.style.ilvl = Some(level);
                self.clear_num_indent_overrides();
            }
        }
        self.apply_props(props, false);
        if let Some(pbdr) = find_wml_child(direct_p_pr, "pBdr") {
            let parsed = parse_p_bdr_element(pbdr);
            self.apply_border_writes(&parsed);
        }
        if let Some(tabs_el) = find_wml_child(direct_p_pr, "tabs") {
            let parsed = parse_tabs_element(tabs_el);
            self.apply_tabs(&parsed);
        }
    }

    fn apply_props(&mut self, props: &[OoxmlProperty], filter_legacy_default: bool) {
        for prop in props {
            if filter_legacy_default
                && prop.local_name == "jc"
                && prop.attributes.get("val").map(String::as_str) == Some("left")
            {
                continue;
            }
            self.apply_single_p_prop(prop);
        }
    }

    fn apply_single_p_prop(&mut self, prop: &OoxmlProperty) {
        match prop.local_name.as_str() {
            "framePr" => {
                if let Some(dc) = parse_frame_pr_drop_cap(prop) {
                    self.style.drop_cap = Some(Arc::new(dc));
                    self.style.set_frame_pr(None);
                } else {
                    if prop.attributes.get("dropCap").map(String::as_str) == Some("none") {
                        self.style.drop_cap = None;
                    }
                    let merged = merge_frame_pr_props(self.style.frame_pr(), prop);
                    self.style.set_frame_pr(merged);
                }
            }
            "jc" => {
                if let Some(val) = prop.attributes.get("val")
                    && let Some(align) = ParagraphAlignment::from_wml(val)
                {
                    self.style.alignment = align;
                    self.style.flags |= PARA_FLAG_EXPLICIT_JC;
                }
            }
            "textAlignment" => {
                if let Some(val) = prop.attributes.get("val")
                    && let Some(align) = ParagraphTextAlignment::from_wml(val)
                {
                    self.style.text_alignment = align;
                }
            }
            "textDirection" => {
                if let Some(dir) = prop
                    .attributes
                    .get("val")
                    .and_then(|v| rocx_fonts::TextDirection::parse_wml(v))
                {
                    self.style.flags = (self.style.flags & !PARA_TEXT_DIRECTION_MASK)
                        | ((u32::from(dir as u8)) << PARA_TEXT_DIRECTION_SHIFT)
                        | PARA_FLAG_EXPLICIT_TEXT_DIRECTION;
                }
            }
            "spacing" => self.apply_spacing(prop),
            "ind" => self.apply_ind(prop),
            "outlineLvl" => {
                if let Some(lvl) = parse_nonneg_u32_attr(prop, "val") {
                    self.style.outline_level = if lvl <= 8 { Some(lvl as u8) } else { None };
                }
            }
            "shd" => {
                let (color, pattern) = resolve_shading_full(&prop.attributes, Some(self.theme));
                self.style.shading_color = color;
                self.style.shading_pattern = pattern;
            }
            _ => self.apply_p_flag_prop(prop),
        }
    }

    fn apply_p_flag_prop(&mut self, prop: &OoxmlProperty) {
        let bit = match prop.local_name.as_str() {
            "keepNext" => PARA_FLAG_KEEP_NEXT,
            "keepLines" => PARA_FLAG_KEEP_LINES,
            "widowControl" => PARA_FLAG_WIDOW_CONTROL,
            "pageBreakBefore" => PARA_FLAG_PAGE_BREAK_BEFORE,
            "contextualSpacing" => PARA_FLAG_CONTEXTUAL_SPACING,
            "bidi" => PARA_FLAG_BIDI,
            "kinsoku" => PARA_FLAG_KINSOKU,
            "overflowPunct" => PARA_FLAG_OVERFLOW_PUNCT,
            "wordWrap" => PARA_FLAG_WORD_WRAP,
            "autoSpaceDN" => PARA_FLAG_AUTO_SPACE_DN,
            "autoSpaceDE" => PARA_FLAG_AUTO_SPACE_DE,
            "suppressAutoHyphens" => PARA_FLAG_SUPPRESS_AUTO_HYPHENS,
            "mirrorIndents" => PARA_FLAG_MIRROR_INDENTS,
            "snapToGrid" => PARA_FLAG_SNAP_TO_GRID,
            "suppressLineNumbers" => PARA_FLAG_SUPPRESS_LINE_NUMBERS,
            "topLinePunct" => PARA_FLAG_TOP_LINE_PUNCT,
            "adjustRightInd" => PARA_FLAG_ADJUST_RIGHT_IND,
            _ => return,
        };
        set_flag_u32(&mut self.style.flags, bit, on_off_prop(prop));
    }

    fn apply_spacing(&mut self, prop: &OoxmlProperty) {
        let attrs = &prop.attributes;
        if let Some(raw) = attrs.get("before")
            && let Some(tw) = parse_twips_measure(raw)
        {
            self.style.space_before_pt = clamp_pt(Twips(tw).to_points().value());
            self.before_lines = None;
        }
        if let Some(raw) = attrs.get("after")
            && let Some(tw) = parse_twips_measure(raw)
        {
            self.style.space_after_pt = clamp_pt(Twips(tw).to_points().value());
            self.after_lines = None;
        }
        if let Some(raw) = attrs.get("beforeLines") {
            self.before_lines = parse_i32(raw);
        }
        if let Some(raw) = attrs.get("afterLines") {
            self.after_lines = parse_i32(raw);
        }
        if let Some(raw) = attrs.get("beforeAutospacing") {
            set_flag_u32(
                &mut self.style.flags,
                PARA_FLAG_BEFORE_AUTOSPACING,
                on_off_str(raw),
            );
        }
        if let Some(raw) = attrs.get("afterAutospacing") {
            set_flag_u32(
                &mut self.style.flags,
                PARA_FLAG_AFTER_AUTOSPACING,
                on_off_str(raw),
            );
        }
        if let Some(raw) = attrs.get("lineRule") {
            match raw.as_str() {
                "auto" => self.line_rule = Some(LineSpacingRule::Auto),
                "exact" => self.line_rule = Some(LineSpacingRule::Exact),
                "atLeast" => self.line_rule = Some(LineSpacingRule::AtLeast),
                _ => {}
            }
        }
        if let Some(raw) = attrs.get("line")
            && let Some(tw) = parse_twips_measure(raw)
        {
            self.line_twips = Some(tw);
        }
    }

    fn apply_ind(&mut self, prop: &OoxmlProperty) {
        let attrs = &prop.attributes;
        let has_left_tw = attrs.contains_key("left") || attrs.contains_key("start");
        let left_chars = attrs
            .get("leftChars")
            .or_else(|| attrs.get("startChars"))
            .and_then(|r| parse_i32(r))
            .map(|c| c.clamp(-50_000, 50_000));
        if let Some(raw) = attrs.get("left").or_else(|| attrs.get("start"))
            && let Some(tw) = parse_twips_measure(raw)
        {
            self.style.indent_left_pt = clamp_signed_pt(Twips(tw).to_points().value());
            self.style.flags |= PARA_FLAG_INDENT_LEFT_OVERRIDES_NUM;
            if left_chars.is_none() {
                self.char_indents.left_chars = None;
            }
        }
        if let Some(lc) = left_chars {
            self.char_indents.left_chars = Some(lc);
            self.style.flags |= PARA_FLAG_INDENT_LEFT_OVERRIDES_NUM;
        } else if has_left_tw {
            self.char_indents.left_chars = None;
        }

        let has_right_tw = attrs.contains_key("right") || attrs.contains_key("end");
        let right_chars = attrs
            .get("rightChars")
            .or_else(|| attrs.get("endChars"))
            .and_then(|r| parse_i32(r))
            .map(|c| c.clamp(-50_000, 50_000));
        if let Some(raw) = attrs.get("right").or_else(|| attrs.get("end"))
            && let Some(tw) = parse_twips_measure(raw)
        {
            self.style.indent_right_pt = clamp_signed_pt(Twips(tw).to_points().value());
            self.style.flags |= PARA_FLAG_INDENT_RIGHT_OVERRIDES_NUM;
            if right_chars.is_none() {
                self.char_indents.right_chars = None;
            }
        }
        if let Some(rc) = right_chars {
            self.char_indents.right_chars = Some(rc);
            self.style.flags |= PARA_FLAG_INDENT_RIGHT_OVERRIDES_NUM;
        } else if has_right_tw {
            self.char_indents.right_chars = None;
        }

        if attrs.contains_key("hanging")
            || attrs.contains_key("firstLine")
            || attrs.contains_key("hangingChars")
            || attrs.contains_key("firstLineChars")
        {
            let hanging = attrs
                .get("hanging")
                .and_then(|r| parse_twips_measure(r))
                .map(|tw| clamp_pt(Twips(tw).to_points().value()))
                .unwrap_or(0.0);
            let first_line = attrs
                .get("firstLine")
                .and_then(|r| parse_twips_measure(r))
                .map(|tw| clamp_signed_pt(Twips(tw).to_points().value()))
                .unwrap_or(0.0);
            self.style.indent_hanging_pt = hanging;
            self.style.indent_first_line_pt = first_line;
            self.char_indents.hanging_chars = attrs
                .get("hangingChars")
                .and_then(|r| parse_i32(r))
                .map(|c| c.clamp(0, 50_000));
            self.char_indents.first_line_chars = attrs
                .get("firstLineChars")
                .and_then(|r| parse_i32(r))
                .map(|c| c.clamp(-50_000, 50_000));
            self.style.flags |= PARA_FLAG_INDENT_FIRST_LINE_OVERRIDES_NUM;
        }
    }

    fn apply_border_writes(&mut self, writes: &[BorderEdgeWrite]) {
        for w in writes {
            let resolved = if matches!(w.val.as_str(), "nil" | "none") {
                w.space_pt.filter(|&s| s > 0).map(|s| ResolvedBorderEdge {
                    val: Arc::from("none"),
                    color: None,
                    width_pt: 0.0,
                    space_pt: f64::from(s).clamp(0.0, MAX_BORDER_SPACE_PT),
                    shadow: false,
                })
            } else {
                let color = w
                    .theme_color
                    .as_deref()
                    .and_then(|tc| {
                        self.theme.resolve_color_with_modifiers(
                            tc,
                            w.theme_tint.as_deref(),
                            w.theme_shade.as_deref(),
                        )
                    })
                    .or_else(|| w.color.as_deref().and_then(RgbColor::from_hex));
                Some(ResolvedBorderEdge {
                    val: Arc::from(w.val.as_str()),
                    color,
                    width_pt: w.size_eighths_pt.map_or(0.5, |e| {
                        (f64::from(e) / 8.0).clamp(0.5, MAX_BORDER_WIDTH_PT)
                    }),
                    space_pt: w
                        .space_pt
                        .map_or(0.0, |s| f64::from(s).clamp(0.0, MAX_BORDER_SPACE_PT)),
                    shadow: w.shadow.unwrap_or(false),
                })
            };
            self.has_any_border = true;
            match w.edge {
                BorderEdgeName::Top => self.borders.top = resolved,
                BorderEdgeName::Left => self.borders.left = resolved,
                BorderEdgeName::Bottom => self.borders.bottom = resolved,
                BorderEdgeName::Right => self.borders.right = resolved,
                BorderEdgeName::Between => self.borders.between = resolved,
                BorderEdgeName::Bar => self.borders.bar = resolved,
            }
        }
    }

    fn apply_tabs(&mut self, tabs: &[TabEdit]) {
        for tab in tabs {
            if tab.alignment == TabStopAlignment::Clear {
                self.tabs_by_pos.remove(&tab.position_twips);
            } else if self.tabs_by_pos.len() < MAX_TABS_PER_LINE
                || self.tabs_by_pos.contains_key(&tab.position_twips)
            {
                self.tabs_by_pos.insert(
                    tab.position_twips,
                    ResolvedTabStop {
                        position_pt: Twips(tab.position_twips).to_points().value(),
                        alignment: tab.alignment,
                        leader: tab.leader,
                    },
                );
            }
        }
    }

    fn finish(
        mut self,
        style_id: Option<Arc<str>>,
        default_run_style: ResolvedRunStyle,
        mark_run_style: Option<Arc<ResolvedRunStyle>>,
    ) -> ResolvedParagraphStyle {
        if let Some(lines) = self.before_lines {
            self.style.space_before_pt = clamp_pt(f64::from(lines) * LINE_UNIT_DEFAULT_PT / 100.0);
        }
        if let Some(lines) = self.after_lines {
            self.style.space_after_pt = clamp_pt(f64::from(lines) * LINE_UNIT_DEFAULT_PT / 100.0);
        }
        if !self.fixed_paragraph_spacing {
            if (self.style.flags & PARA_FLAG_BEFORE_AUTOSPACING) != 0 {
                self.style.space_before_pt = AUTO_SPACING_PT;
            }
            if (self.style.flags & PARA_FLAG_AFTER_AUTOSPACING) != 0 {
                self.style.space_after_pt = AUTO_SPACING_PT;
            }
        }
        self.style.line_spacing = resolve_line_spacing(self.line_twips, self.line_rule);
        if !self.allow_contextual_spacing {
            self.style.flags &= !PARA_FLAG_CONTEXTUAL_SPACING;
        }
        self.style.style_id = style_id;
        self.style.default_run_style = default_run_style;
        if let Some(mrs) = mark_run_style {
            let extra = Arc::make_mut(
                self.style
                    .extra
                    .get_or_insert_with(|| Arc::new(ParagraphStyleExtra::default())),
            );
            extra.mark_run_style = Some((*mrs).clone());
        }
        if !self.char_indents.is_empty() {
            let extra = Arc::make_mut(
                self.style
                    .extra
                    .get_or_insert_with(|| Arc::new(ParagraphStyleExtra::default())),
            );
            extra.char_indents = Some(self.char_indents);
            let fallback_unit = f64::from(self.style.default_run_style.font_size_pt.max(1.0));
            self.style.apply_char_unit_indents(fallback_unit);
        }
        if self.has_any_border {
            self.style.borders = Some(Arc::new(self.borders));
        }
        if !self.tabs_by_pos.is_empty() {
            let stops: Vec<ResolvedTabStop> = self.tabs_by_pos.into_values().collect();
            self.style.tab_stops = Arc::from(stops);
        }
        self.style
    }
}

fn active_table_regions(ctx: &TableCellStyleContext<'_>) -> Vec<TableStyleRegion> {
    let mut regions = vec![TableStyleRegion::WholeTable];
    if ctx.row_count == 0 || ctx.col_count == 0 {
        return regions;
    }
    let last_row_idx = ctx.row_count - 1;
    let last_col_idx = ctx.col_count - 1;
    let is_first_row = ctx.tbl_look.first_row && ctx.row_index == 0;
    let is_last_row = ctx.tbl_look.last_row && ctx.row_index == last_row_idx;
    let is_first_col = ctx.tbl_look.first_col && ctx.col_index == 0;
    let is_last_col = ctx.tbl_look.last_col && ctx.col_index == last_col_idx;

    if !ctx.tbl_look.no_v_band && !is_first_col && !is_last_col {
        let adj_col = ctx.col_index - usize::from(ctx.tbl_look.first_col);
        regions.push(if adj_col.is_multiple_of(2) {
            TableStyleRegion::Band1Vert
        } else {
            TableStyleRegion::Band2Vert
        });
    }
    if !ctx.tbl_look.no_h_band && !is_first_row && !is_last_row {
        let adj_row = ctx.row_index - usize::from(ctx.tbl_look.first_row);
        regions.push(if adj_row.is_multiple_of(2) {
            TableStyleRegion::Band1Horz
        } else {
            TableStyleRegion::Band2Horz
        });
    }
    if is_first_col {
        regions.push(TableStyleRegion::FirstCol);
    }
    if is_last_col {
        regions.push(TableStyleRegion::LastCol);
    }
    if is_first_row {
        regions.push(TableStyleRegion::FirstRow);
    }
    if is_last_row {
        regions.push(TableStyleRegion::LastRow);
    }
    if is_first_row && is_first_col {
        regions.push(TableStyleRegion::NwCell);
    }
    if is_first_row && is_last_col {
        regions.push(TableStyleRegion::NeCell);
    }
    if is_last_row && is_first_col {
        regions.push(TableStyleRegion::SwCell);
    }
    if is_last_row && is_last_col {
        regions.push(TableStyleRegion::SeCell);
    }
    regions
}

pub(crate) const TABLE_CONDITION_PRECEDENCE: [TableStyleRegion; 13] = [
    TableStyleRegion::WholeTable,
    TableStyleRegion::Band1Vert,
    TableStyleRegion::Band2Vert,
    TableStyleRegion::Band1Horz,
    TableStyleRegion::Band2Horz,
    TableStyleRegion::FirstCol,
    TableStyleRegion::LastCol,
    TableStyleRegion::FirstRow,
    TableStyleRegion::LastRow,
    TableStyleRegion::NwCell,
    TableStyleRegion::NeCell,
    TableStyleRegion::SwCell,
    TableStyleRegion::SeCell,
];

const CNF_VAL_BITS: [TableStyleRegion; 12] = [
    TableStyleRegion::FirstRow,
    TableStyleRegion::LastRow,
    TableStyleRegion::FirstCol,
    TableStyleRegion::LastCol,
    TableStyleRegion::Band1Vert,
    TableStyleRegion::Band2Vert,
    TableStyleRegion::Band1Horz,
    TableStyleRegion::Band2Horz,
    TableStyleRegion::NeCell,
    TableStyleRegion::NwCell,
    TableStyleRegion::SeCell,
    TableStyleRegion::SwCell,
];

const CNF_ATTRS: [(&str, TableStyleRegion); 12] = [
    ("firstRow", TableStyleRegion::FirstRow),
    ("lastRow", TableStyleRegion::LastRow),
    ("firstColumn", TableStyleRegion::FirstCol),
    ("lastColumn", TableStyleRegion::LastCol),
    ("oddVBand", TableStyleRegion::Band1Vert),
    ("evenVBand", TableStyleRegion::Band2Vert),
    ("oddHBand", TableStyleRegion::Band1Horz),
    ("evenHBand", TableStyleRegion::Band2Horz),
    ("firstRowFirstColumn", TableStyleRegion::NwCell),
    ("firstRowLastColumn", TableStyleRegion::NeCell),
    ("lastRowFirstColumn", TableStyleRegion::SwCell),
    ("lastRowLastColumn", TableStyleRegion::SeCell),
];

pub(crate) fn read_cnf_style_into(cnf: &OoxmlElement, into: &mut BTreeSet<u8>, allow_clear: bool) {
    if let Some(val) = cnf.wml_attr("val") {
        for (idx, ch) in val.chars().take(CNF_VAL_BITS.len()).enumerate() {
            if ch == '1' {
                into.insert(CNF_VAL_BITS[idx] as u8);
            }
        }
    }
    for &(attr_name, region) in &CNF_ATTRS {
        if let Some(raw) = cnf.wml_attr(attr_name) {
            if on_off_str(raw) {
                into.insert(region as u8);
            } else if allow_clear {
                into.remove(&(region as u8));
            }
        }
    }
}

pub(crate) fn merge_cnf_style_regions(
    base: &[TableStyleRegion],
    cnf: &OoxmlElement,
) -> Vec<TableStyleRegion> {
    let mut active: BTreeSet<u8> = base.iter().map(|r| *r as u8).collect();
    read_cnf_style_into(cnf, &mut active, true);
    TABLE_CONDITION_PRECEDENCE
        .iter()
        .copied()
        .filter(|r| active.contains(&(*r as u8)))
        .collect()
}

fn parse_doc_defaults(styles_root: &OoxmlElement, theme: &ThemeCatalog) -> DocDefaults {
    let mut defaults = DocDefaults::default();
    let Some(dd) = find_wml_child(styles_root, "docDefaults") else {
        return defaults;
    };
    if let Some(ppr_def) = find_wml_child(dd, "pPrDefault")
        && let Some(ppr) = find_wml_child(ppr_def, "pPr")
    {
        defaults.p_pr = extract_simple_wml_props(ppr, &["pBdr", "tabs", "pPrChange"]);
        if let Some(pbdr) = find_wml_child(ppr, "pBdr") {
            defaults.p_borders = parse_p_bdr_element(pbdr);
        }
        if let Some(tabs) = find_wml_child(ppr, "tabs") {
            defaults.tabs = parse_tabs_element(tabs);
        }
    }
    if let Some(rpr_def) = find_wml_child(dd, "rPrDefault")
        && let Some(rpr) = find_wml_child(rpr_def, "rPr")
    {
        defaults.r_pr = extract_simple_wml_props(rpr, &["rPrChange"]);
        defaults.opentype = read_rpr_opentype(rpr);
        defaults.variations = read_rpr_variations(rpr);
        defaults.text_effects = parse_w14_text_effects(rpr, theme).map(Arc::new);
    }
    defaults
}

fn collect_style_xml_extras(
    styles_root: &OoxmlElement,
    theme: &ThemeCatalog,
) -> BTreeMap<String, StyleXmlExtras> {
    let mut map = BTreeMap::new();
    for node in &styles_root.children {
        let Some(elem) = node.as_element() else {
            continue;
        };
        if !elem.is_wml("style") {
            continue;
        }
        let Some(id) = elem.wml_attr("styleId") else {
            continue;
        };
        if !is_valid_style_id(id) {
            continue;
        }
        let mut extras = StyleXmlExtras::default();
        if let Some(ppr) = find_wml_child(elem, "pPr") {
            if let Some(tabs) = find_wml_child(ppr, "tabs") {
                extras.tabs = parse_tabs_element(tabs);
            }
            if let Some(num_pr) = find_wml_child(ppr, "numPr") {
                let (num_id, ilvl) = parse_num_pr_element(num_pr);
                extras.num_id = num_id;
                extras.ilvl = ilvl;
            }
        }
        if let Some(tbl_pr) = find_wml_child(elem, "tblPr")
            && let Some(mar) = find_wml_child(tbl_pr, "tblCellMar")
        {
            extras.table_margins.tbl_cell_mar = parse_margin_container(mar);
        }
        if let Some(tc_pr) = find_wml_child(elem, "tcPr")
            && let Some(mar) = find_wml_child(tc_pr, "tcMar")
        {
            extras.table_margins.tc_mar = parse_margin_container(mar);
        }
        if let Some(r_pr) = find_wml_child(elem, "rPr") {
            extras.r_pr_opentype = read_rpr_opentype(r_pr);
            extras.r_pr_variations = read_rpr_variations(r_pr);
            extras.r_pr_text_effects = parse_w14_text_effects(r_pr, theme).map(Arc::new);
        }
        for child in &elem.children {
            let Some(ce) = child.as_element() else {
                continue;
            };
            if ce.is_wml("tblStylePr")
                && let Some(region) = ce.wml_attr("type").and_then(TableStyleRegion::from_wml_str)
            {
                if let Some(tc_pr) = find_wml_child(ce, "tcPr")
                    && let Some(mar) = find_wml_child(tc_pr, "tcMar")
                {
                    extras
                        .table_margins
                        .cond_tc_mar
                        .push((region, parse_margin_container(mar)));
                }
                if let Some(r_pr) = find_wml_child(ce, "rPr") {
                    let ot = read_rpr_opentype(r_pr);
                    let vars = read_rpr_variations(r_pr);
                    if !ot.is_default() || !vars.is_empty() {
                        extras.cond_r_pr_typo.push((region, ot, vars));
                    }
                    if let Some(fx) = parse_w14_text_effects(r_pr, theme) {
                        extras.cond_r_pr_effects.push((region, Arc::new(fx)));
                    }
                }
            }
        }
        map.insert(id.to_owned(), extras);
    }
    map
}

fn update_default_style_id(
    kind: StyleKind,
    style_id: &str,
    is_default: bool,
    default_p: &mut Option<String>,
    default_c: &mut Option<String>,
    default_t: &mut Option<String>,
) {
    let slot = match kind {
        StyleKind::Paragraph => default_p,
        StyleKind::Character => default_c,
        StyleKind::Table => default_t,
        StyleKind::Numbering => return,
    };
    if is_default {
        *slot = Some(style_id.to_owned());
    } else if slot.as_deref() == Some(style_id) {
        *slot = None;
    }
}

fn parse_frame_pr_drop_cap(prop: &OoxmlProperty) -> Option<DropCapLayoutSpec> {
    let mode = match prop.attributes.get("dropCap").map(String::as_str) {
        Some("drop") => DropCapMode::Dropped,
        Some("margin") => DropCapMode::InMargin,
        _ => return None,
    };
    let lines = prop
        .attributes
        .get("lines")
        .and_then(|v| v.parse::<u8>().ok())
        .unwrap_or(DropCapSpec::DEFAULT_LINES)
        .clamp(DropCapSpec::MIN_LINES, DropCapSpec::MAX_LINES);
    let distance_pt = prop
        .attributes
        .get("hSpace")
        .and_then(|v| parse_twips_measure(v))
        .map(|tw| (f64::from(tw) / 20.0).clamp(0.0, 72.0))
        .unwrap_or(0.0);
    Some(DropCapLayoutSpec {
        mode,
        lines,
        distance_pt,
    })
}

fn parse_frame_align(raw: &str) -> Option<FrameAlign> {
    match raw {
        "left" => Some(FrameAlign::Left),
        "center" => Some(FrameAlign::Center),
        "right" => Some(FrameAlign::Right),
        "top" => Some(FrameAlign::Top),
        "bottom" => Some(FrameAlign::Bottom),
        "inside" => Some(FrameAlign::Inside),
        "outside" => Some(FrameAlign::Outside),
        "inline" => Some(FrameAlign::Inline),
        _ => None,
    }
}

fn merge_frame_pr_props(
    base: Option<&ResolvedFramePr>,
    prop: &OoxmlProperty,
) -> Option<ResolvedFramePr> {
    let has_non_dropcap_attr = prop.attributes.keys().any(|k| k != "dropCap");
    if base.is_none() && !has_non_dropcap_attr {
        return None;
    }
    let mut out = base.cloned().unwrap_or_default();
    if let Some(w_raw) = prop.attributes.get("w")
        && let Some(tw) = parse_twips_measure(w_raw)
    {
        out.width_pt = (tw > 0).then(|| (f64::from(tw) / 20.0).min(2000.0));
    }
    if let Some(h_raw) = prop.attributes.get("h")
        && let Some(tw) = parse_twips_measure(h_raw)
    {
        out.height_pt = (tw > 0).then(|| (f64::from(tw) / 20.0).min(2000.0));
    }
    if let Some(rule) = prop.attributes.get("hRule").map(String::as_str) {
        out.h_rule = match rule {
            "atLeast" => FrameHeightRule::AtLeast,
            "exact" => FrameHeightRule::Exact,
            _ => FrameHeightRule::Auto,
        };
    }
    if let Some(hs) = prop.attributes.get("hSpace").and_then(|v| parse_twips_measure(v)) {
        out.h_space_pt = (f64::from(hs) / 20.0).clamp(0.0, 288.0);
    }
    if let Some(vs) = prop.attributes.get("vSpace").and_then(|v| parse_twips_measure(v)) {
        out.v_space_pt = (f64::from(vs) / 20.0).clamp(0.0, 288.0);
    }
    if let Some(wrap) = prop.attributes.get("wrap").map(String::as_str) {
        out.wrap = match wrap {
            "around" => FrameWrap::Around,
            "notBeside" => FrameWrap::NotBeside,
            "none" => FrameWrap::None,
            "through" => FrameWrap::Through,
            "tight" => FrameWrap::Tight,
            _ => FrameWrap::Auto,
        };
    }
    if let Some(ha) = prop.attributes.get("hAnchor").map(String::as_str) {
        out.h_anchor = match ha {
            "page" => FrameHAnchor::Page,
            "margin" => FrameHAnchor::Margin,
            _ => FrameHAnchor::Text,
        };
    }
    if let Some(va) = prop.attributes.get("vAnchor").map(String::as_str) {
        out.v_anchor = match va {
            "page" => FrameVAnchor::Page,
            "margin" => FrameVAnchor::Margin,
            _ => FrameVAnchor::Text,
        };
    }
    if let Some(x_raw) = prop.attributes.get("x")
        && let Some(tw) = parse_twips_measure(x_raw)
    {
        out.x_pt = Some((f64::from(tw) / 20.0).clamp(-2000.0, 2000.0));
        out.x_align = None;
    }
    if let Some(xa) = prop
        .attributes
        .get("xAlign")
        .and_then(|v| parse_frame_align(v))
    {
        out.x_align = Some(xa);
    }
    if let Some(y_raw) = prop.attributes.get("y")
        && let Some(tw) = parse_twips_measure(y_raw)
    {
        out.y_pt = Some((f64::from(tw) / 20.0).clamp(-2000.0, 2000.0));
        out.y_align = None;
    }
    if let Some(ya) = prop
        .attributes
        .get("yAlign")
        .and_then(|v| parse_frame_align(v))
    {
        out.y_align = Some(ya);
    }
    if let Some(lock) = prop.attributes.get("anchorLock").map(String::as_str) {
        out.lock_anchor = !matches!(lock, "0" | "false" | "off");
    }
    Some(out)
}

pub(crate) fn extract_simple_wml_props(
    container: &OoxmlElement,
    skip: &[&str],
) -> Vec<OoxmlProperty> {
    let mut out = Vec::new();
    for node in &container.children {
        let Some(ce) = node.as_element() else {
            continue;
        };
        if ce.namespace != XmlNamespace::Wml || skip.contains(&ce.local_name.as_ref()) {
            continue;
        }
        if !ce.children.is_empty() {
            continue;
        }
        let mut attributes = BTreeMap::new();
        for attr in &ce.attributes {
            if attr.namespace == XmlNamespace::Wml || attr.namespace == XmlNamespace::None {
                attributes.insert(
                    attr.local_name.as_ref().to_owned(),
                    attr.value.as_ref().to_owned(),
                );
            }
        }
        out.push(OoxmlProperty {
            local_name: ce.local_name.as_ref().to_owned(),
            attributes,
        });
    }
    out
}

pub(crate) fn parse_tabs_element(tabs_el: &OoxmlElement) -> Vec<TabEdit> {
    let mut out = Vec::new();
    for node in &tabs_el.children {
        let Some(tab) = node.as_element() else {
            continue;
        };
        if !tab.is_wml("tab") {
            continue;
        }
        let Some(pos) = tab.wml_attr("pos").and_then(parse_twips_measure) else {
            continue;
        };
        let Some(alignment) = tab.wml_attr("val").and_then(TabStopAlignment::from_wml) else {
            continue;
        };
        let leader = tab
            .wml_attr("leader")
            .map(TabStopLeader::from_wml)
            .unwrap_or(TabStopLeader::None);
        out.push(TabEdit {
            position_twips: pos,
            alignment,
            leader,
        });
    }
    out
}

fn parse_num_pr_element(num_pr: &OoxmlElement) -> (Option<String>, Option<u8>) {
    let num_id = find_wml_child(num_pr, "numId")
        .and_then(|e| e.wml_attr("val"))
        .map(str::to_owned);
    let ilvl = find_wml_child(num_pr, "ilvl")
        .and_then(|e| e.wml_attr("val"))
        .and_then(|v| v.parse::<u8>().ok())
        .filter(|lvl| *lvl <= 8);
    (num_id, ilvl)
}

fn parse_p_bdr_element(pbdr: &OoxmlElement) -> Vec<BorderEdgeWrite> {
    let mut out = Vec::new();
    for node in &pbdr.children {
        let Some(ce) = node.as_element() else {
            continue;
        };
        if ce.namespace != XmlNamespace::Wml {
            continue;
        }
        let edge = match ce.local_name.as_ref() {
            "top" => BorderEdgeName::Top,
            "left" | "start" => BorderEdgeName::Left,
            "bottom" => BorderEdgeName::Bottom,
            "right" | "end" => BorderEdgeName::Right,
            "between" => BorderEdgeName::Between,
            "bar" => BorderEdgeName::Bar,
            _ => continue,
        };
        let Some(val) = ce.wml_attr("val") else {
            continue;
        };
        let mut write = BorderEdgeWrite::new(edge, val);
        write.size_eighths_pt = ce.wml_attr("sz").and_then(|v| v.parse::<u32>().ok());
        write.space_pt = ce.wml_attr("space").and_then(|v| v.parse::<u32>().ok());
        write.color = ce.wml_attr("color").map(str::to_owned);
        write.theme_color = ce.wml_attr("themeColor").map(str::to_owned);
        write.theme_tint = ce.wml_attr("themeTint").map(str::to_owned);
        write.theme_shade = ce.wml_attr("themeShade").map(str::to_owned);
        write.shadow = ce.wml_attr("shadow").map(on_off_str);
        write.frame = ce.wml_attr("frame").map(on_off_str);
        out.push(write);
    }
    out
}

pub(crate) fn parse_border_from_element(
    el: &OoxmlElement,
    theme: Option<&ThemeCatalog>,
) -> Option<ResolvedBorderEdge> {
    let mut attrs = BTreeMap::new();
    for attr in &el.attributes {
        if matches!(attr.namespace, XmlNamespace::Wml | XmlNamespace::None) {
            attrs.insert(attr.local_name.to_string(), attr.value.to_string());
        }
    }
    parse_border_from_map(&attrs, theme)
}

pub(crate) fn parse_border_from_map(
    attrs: &BTreeMap<String, String>,
    theme: Option<&ThemeCatalog>,
) -> Option<ResolvedBorderEdge> {
    let val = attrs.get("val")?;
    if matches!(val.as_str(), "nil" | "none") {
        return None;
    }
    let width_pt = attrs
        .get("sz")
        .and_then(|v| v.parse::<u32>().ok())
        .map_or(0.5, |e| {
            (f64::from(e) / 8.0).clamp(0.5, MAX_BORDER_WIDTH_PT)
        });
    let space_pt = attrs
        .get("space")
        .and_then(|v| v.parse::<u32>().ok())
        .map_or(0.0, |s| f64::from(s).clamp(0.0, MAX_BORDER_SPACE_PT));
    let color = attrs
        .get("themeColor")
        .and_then(|tc| {
            theme.and_then(|t| {
                t.resolve_color_with_modifiers(
                    tc,
                    attrs.get("themeTint").map(String::as_str),
                    attrs.get("themeShade").map(String::as_str),
                )
            })
        })
        .or_else(|| attrs.get("color").and_then(|c| RgbColor::from_hex(c)));
    let shadow = attrs.get("shadow").is_some_and(|s| on_off_str(s));
    Some(ResolvedBorderEdge {
        val: Arc::from(val.as_str()),
        color,
        width_pt,
        space_pt,
        shadow,
    })
}

fn resolve_wml_color_attr(prop: &OoxmlProperty, theme: &ThemeCatalog) -> Option<RgbColor> {
    if let Some(theme_slot) = prop.attributes.get("themeColor")
        && let Some(rgb) = theme.resolve_color_with_modifiers(
            theme_slot,
            prop.attributes.get("themeTint").map(String::as_str),
            prop.attributes.get("themeShade").map(String::as_str),
        )
    {
        return Some(rgb);
    }
    prop.attributes
        .get("val")
        .and_then(|v| RgbColor::from_hex(v))
}

pub(crate) fn resolve_shading_full(
    attrs: &BTreeMap<String, String>,
    theme: Option<&ThemeCatalog>,
) -> (Option<RgbColor>, Option<ShadingPatternSpec>) {
    let val = attrs.get("val").map(String::as_str).unwrap_or("clear");
    if val == "nil" || val == "none" {
        return (None, None);
    }

    let bg = attrs
        .get("themeFill")
        .and_then(|slot| {
            theme.and_then(|t| {
                t.resolve_color_with_modifiers(
                    slot,
                    attrs.get("themeFillTint").map(String::as_str),
                    attrs.get("themeFillShade").map(String::as_str),
                )
            })
        })
        .or_else(|| attrs.get("fill").and_then(|f| RgbColor::from_hex(f)));

    let fg = attrs
        .get("themeColor")
        .and_then(|slot| {
            theme.and_then(|t| {
                t.resolve_color_with_modifiers(
                    slot,
                    attrs.get("themeTint").map(String::as_str),
                    attrs.get("themeShade").map(String::as_str),
                )
            })
        })
        .or_else(|| attrs.get("color").and_then(|c| RgbColor::from_hex(c)));

    if val == "clear" {
        return (bg, None);
    }
    if val == "solid" {
        return (Some(fg.unwrap_or(RgbColor::new(0, 0, 0))), None);
    }
    if let Some(pct_frac) = parse_shd_pct_fraction(val) {
        let bg_rgb = bg.unwrap_or(RgbColor::new(255, 255, 255));
        let fg_rgb = fg.unwrap_or(RgbColor::new(0, 0, 0));
        let blend = |a: u8, b: u8| -> u8 {
            ((f64::from(a) * (1.0 - pct_frac) + f64::from(b) * pct_frac)
                .round()
                .clamp(0.0, 255.0)) as u8
        };
        return (
            Some(RgbColor::new(
                blend(bg_rgb.r, fg_rgb.r),
                blend(bg_rgb.g, fg_rgb.g),
                blend(bg_rgb.b, fg_rgb.b),
            )),
            None,
        );
    }
    if let Some(pat) = parse_shading_pattern(val) {
        let bg_rgb = bg.unwrap_or(RgbColor::new(255, 255, 255));
        let fg_rgb = fg.unwrap_or(RgbColor::new(0, 0, 0));
        return (
            Some(bg_rgb),
            Some(ShadingPatternSpec {
                pattern: pat,
                fg_color: fg_rgb,
            }),
        );
    }
    (bg, None)
}

fn parse_shd_pct_fraction(val: &str) -> Option<f64> {
    let raw = val.strip_prefix("pct")?;
    let frac = match raw {
        "12" => 0.125,
        "37" => 0.375,
        "62" => 0.625,
        "87" => 0.875,
        _ => (raw.parse::<f64>().ok()? / 100.0).clamp(0.0, 1.0),
    };
    Some(frac)
}

fn parse_shading_pattern(val: &str) -> Option<ShadingPattern> {
    match val {
        "horzStripe" => Some(ShadingPattern::HorzStripe),
        "vertStripe" => Some(ShadingPattern::VertStripe),
        "diagStripe" => Some(ShadingPattern::DiagStripe),
        "reverseDiagStripe" => Some(ShadingPattern::ReverseDiagStripe),
        "horzCross" => Some(ShadingPattern::HorzCross),
        "diagCross" => Some(ShadingPattern::DiagCross),
        "thinHorzStripe" => Some(ShadingPattern::ThinHorzStripe),
        "thinVertStripe" => Some(ShadingPattern::ThinVertStripe),
        "thinDiagStripe" => Some(ShadingPattern::ThinDiagStripe),
        "thinReverseDiagStripe" => Some(ShadingPattern::ThinReverseDiagStripe),
        "thinHorzCross" => Some(ShadingPattern::ThinHorzCross),
        "thinDiagCross" => Some(ShadingPattern::ThinDiagCross),
        _ => None,
    }
}

fn should_drop_legacy_default_run_prop(prop: &OoxmlProperty, filter: LegacyTableFilter) -> bool {
    let drop_sz = prop.local_name == "sz" && filter.drop_sz;
    let drop_sz_cs = prop.local_name == "szCs" && filter.drop_sz_cs;
    if !drop_sz && !drop_sz_cs {
        return false;
    }
    matches!(
        prop.attributes.get("val").map(String::as_str),
        Some("22" | "24")
    )
}

fn props_have_positive_sz(props: &[OoxmlProperty], local_name: &str) -> bool {
    props
        .iter()
        .any(|p| p.local_name == local_name && parse_positive_u32_attr(p, "val").is_some())
}

fn style_id_from_props<'a>(props: &'a [OoxmlProperty], local_name: &str) -> Option<&'a str> {
    let mut out: Option<&'a str> = None;
    for prop in props {
        if prop.local_name == local_name {
            let val = prop.attributes.get("val").map(String::as_str);
            out = val.filter(|id| is_valid_style_id(id));
        }
    }
    out
}

fn is_valid_style_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_STYLE_ID_LEN && !id.chars().any(char::is_control)
}

fn resolve_font_slot<'a>(
    theme_token: Option<&'a str>,
    explicit: Option<&'a str>,
    theme: &'a ThemeCatalog,
) -> Option<&'a str> {
    if let Some(tok) = theme_token
        && let Some(resolved) = theme.resolve_font(tok)
    {
        return Some(resolved);
    }
    if let Some(exp) = explicit {
        return Some(theme.resolve_font(exp).unwrap_or(exp));
    }
    None
}

fn toggle_index(local_name: &str) -> Option<usize> {
    match local_name {
        "b" => Some(0),
        "bCs" => Some(1),
        "caps" => Some(2),
        "emboss" => Some(3),
        "i" => Some(4),
        "iCs" => Some(5),
        "imprint" => Some(6),
        "outline" => Some(7),
        "shadow" => Some(8),
        "smallCaps" => Some(9),
        "strike" => Some(10),
        "vanish" => Some(11),
        _ => None,
    }
}

fn on_off_prop(prop: &OoxmlProperty) -> bool {
    prop.attributes.get("val").is_none_or(|raw| on_off_str(raw))
}

pub(crate) fn on_off_str(raw: &str) -> bool {
    !matches!(raw, "0" | "false" | "off")
}

fn set_flag(flags: &mut u16, bit: u16, enabled: bool) {
    if enabled {
        *flags |= bit;
    } else {
        *flags &= !bit;
    }
}

fn set_flag_u32(flags: &mut u32, bit: u32, enabled: bool) {
    if enabled {
        *flags |= bit;
    } else {
        *flags &= !bit;
    }
}

pub(crate) fn parse_margin_container(container: &OoxmlElement) -> PartialMarginsPt {
    let read_side = |primary: &str, alt: Option<&str>| -> Option<f64> {
        let el = find_wml_child(container, primary)
            .or_else(|| alt.and_then(|name| find_wml_child(container, name)))?;
        if el.wml_attr("type") == Some("nil") {
            return Some(0.0);
        }
        let raw = el.wml_attr("w")?;
        let tw = parse_twips_measure(raw)?;
        (tw >= 0).then(|| clamp_pt(Twips(tw).to_points().value()))
    };
    PartialMarginsPt {
        top: read_side("top", None),
        left: read_side("left", Some("start")),
        bottom: read_side("bottom", None),
        right: read_side("right", Some("end")),
    }
}

fn parse_default_tab_stop_pt(settings_root: Option<&OoxmlElement>) -> f64 {
    let twips = settings_root
        .and_then(|root| find_wml_child(root, "defaultTabStop"))
        .and_then(|el| el.wml_attr("val"))
        .and_then(parse_twips_measure)
        .filter(|&v| v > 0)
        .unwrap_or(DEFAULT_TAB_STOP_TWIPS);
    Twips(twips).to_points().value()
}

fn parse_theme_east_asia_lang(settings_root: Option<&OoxmlElement>) -> Option<String> {
    settings_root
        .and_then(|root| find_wml_child(root, "themeFontLang"))
        .and_then(|el| el.wml_attr("eastAsia"))
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "x-none")
        .map(ToOwned::to_owned)
}

fn parse_kinsoku_settings(settings_root: Option<&OoxmlElement>) -> KinsokuSettings {
    let Some(root) = settings_root else {
        return KinsokuSettings::default();
    };
    let mut out = KinsokuSettings::default();
    for child in &root.children {
        let Some(el) = child.as_element() else {
            continue;
        };
        if el.namespace != XmlNamespace::Wml {
            continue;
        }
        match el.local_name.as_ref() {
            "strictFirstAndLastChars" => {
                out.strict_first_and_last_chars = el.wml_attr("val").is_none_or(on_off_str);
            }
            "noLineBreaksBefore" if out.no_line_breaks_before.len() < MAX_KINSOKU_SETTINGS_ENTRIES => {
                push_kinsoku_entry(el, &mut out.no_line_breaks_before);
            }
            "noLineBreaksAfter" if out.no_line_breaks_after.len() < MAX_KINSOKU_SETTINGS_ENTRIES => {
                push_kinsoku_entry(el, &mut out.no_line_breaks_after);
            }
            _ => {}
        }
    }
    out
}

fn push_kinsoku_entry(el: &OoxmlElement, target: &mut Vec<(Option<String>, String)>) {
    let Some(val) = el.wml_attr("val") else {
        return;
    };
    let bounded_val: String = val.chars().take(MAX_KINSOKU_CHARS_LEN).collect();
    let lang = el
        .wml_attr("lang")
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty() && s != "x-none");
    target.push((lang, bounded_val));
}

fn lookup_kinsoku_list<'a>(
    entries: &'a [(Option<String>, String)],
    locale: CjkLocale,
    lang_tag: Option<&str>,
) -> Option<&'a str> {
    if entries.is_empty() {
        return None;
    }
    if let Some(tag) = lang_tag.map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()) {
        if let Some((_, v)) = entries.iter().find(|(l, _)| l.as_deref() == Some(tag.as_str())) {
            return Some(v.as_str());
        }
        let primary = tag.split('-').next().unwrap_or("");
        if let Some((_, v)) = entries.iter().find(|(l, _)| {
            l.as_deref()
                .is_some_and(|k| k == primary || k.split('-').next() == Some(primary))
        }) {
            return Some(v.as_str());
        }
    }
    if locale != CjkLocale::Generic
        && let Some((_, v)) = entries
            .iter()
            .find(|(l, _)| l.as_deref().and_then(CjkLocale::from_lang_tag) == Some(locale))
    {
        return Some(v.as_str());
    }
    entries
        .iter()
        .find(|(l, _)| l.is_none())
        .map(|(_, v)| v.as_str())
}

fn hash_kinsoku_settings(h: &mut Sha256, ks: &KinsokuSettings) {
    h.update([u8::from(ks.strict_first_and_last_chars)]);
    for list in [&ks.no_line_breaks_before, &ks.no_line_breaks_after] {
        h.update((list.len() as u64).to_le_bytes());
        for (lang, val) in list {
            hash_opt_str(h, lang.as_deref());
            hash_opt_str(h, Some(val.as_str()));
        }
    }
}

pub(crate) fn find_wml_child<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml(local))
        .map(Arc::as_ref)
}

pub(crate) fn last_wml_child<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    elem.children
        .iter()
        .rev()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml(local))
        .map(Arc::as_ref)
}

pub(crate) fn effective_pr_for_mode<'a>(
    direct_pr: Option<&'a OoxmlElement>,
    change_local: &str,
    container_local: &str,
    mode: MarkupViewMode,
) -> Option<&'a OoxmlElement> {
    let pr = direct_pr?;
    if mode == MarkupViewMode::Original
        && let Some(pr_change) = last_wml_child(pr, change_local)
    {
        return find_wml_child(pr_change, container_local);
    }
    Some(pr)
}

pub(crate) fn effective_pr_for_mode_arc(
    direct_pr: Option<&Arc<OoxmlElement>>,
    change_local: &str,
    container_local: &str,
    mode: MarkupViewMode,
) -> Option<Arc<OoxmlElement>> {
    let pr = direct_pr?;
    if mode == MarkupViewMode::Original
        && let Some(pr_change) = last_wml_child(pr, change_local)
    {
        return pr_change
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml(container_local))
            .cloned();
    }
    Some(Arc::clone(pr))
}

pub(crate) fn effective_p_pr_for_mode(
    direct_p_pr: Option<&OoxmlElement>,
    mode: MarkupViewMode,
) -> Option<&OoxmlElement> {
    effective_pr_for_mode(direct_p_pr, "pPrChange", "pPr", mode)
}

pub(crate) fn effective_r_pr_for_mode(
    direct_r_pr: Option<&OoxmlElement>,
    mode: MarkupViewMode,
) -> Option<&OoxmlElement> {
    effective_pr_for_mode(direct_r_pr, "rPrChange", "rPr", mode)
}

pub(crate) fn effective_tbl_pr_for_mode(
    direct_tbl_pr: Option<&OoxmlElement>,
    mode: MarkupViewMode,
) -> Option<&OoxmlElement> {
    effective_pr_for_mode(direct_tbl_pr, "tblPrChange", "tblPr", mode)
}

pub(crate) fn effective_tr_pr_for_mode(
    direct_tr_pr: Option<&OoxmlElement>,
    mode: MarkupViewMode,
) -> Option<&OoxmlElement> {
    effective_pr_for_mode(direct_tr_pr, "trPrChange", "trPr", mode)
}

pub(crate) fn effective_tbl_pr_ex_for_mode(
    direct_tbl_pr_ex: Option<&OoxmlElement>,
    mode: MarkupViewMode,
) -> Option<&OoxmlElement> {
    effective_pr_for_mode(direct_tbl_pr_ex, "tblPrExChange", "tblPrEx", mode)
}

pub(crate) fn effective_tc_pr_for_mode(
    direct_tc_pr: Option<&OoxmlElement>,
    mode: MarkupViewMode,
) -> Option<&OoxmlElement> {
    effective_pr_for_mode(direct_tc_pr, "tcPrChange", "tcPr", mode)
}

pub(crate) fn effective_tc_pr_for_mode_arc(
    direct_tc_pr: Option<&Arc<OoxmlElement>>,
    mode: MarkupViewMode,
) -> Option<Arc<OoxmlElement>> {
    effective_pr_for_mode_arc(direct_tc_pr, "tcPrChange", "tcPr", mode)
}

pub(crate) fn effective_tbl_grid_for_mode(
    direct_tbl_grid: Option<&OoxmlElement>,
    mode: MarkupViewMode,
) -> Option<&OoxmlElement> {
    effective_pr_for_mode(direct_tbl_grid, "tblGridChange", "tblGrid", mode)
}

fn parse_positive_u32_attr(prop: &OoxmlProperty, attr: &str) -> Option<u32> {
    let raw = prop.attributes.get(attr)?;
    let val = raw.parse::<u32>().ok()?;
    (val > 0).then_some(val)
}

fn parse_nonneg_u32_attr(prop: &OoxmlProperty, attr: &str) -> Option<u32> {
    prop.attributes.get(attr)?.parse::<u32>().ok()
}

fn parse_signed_i32_attr(prop: &OoxmlProperty, attr: &str) -> Option<i32> {
    parse_i32(prop.attributes.get(attr)?)
}

fn parse_fit_text_prop(prop: &OoxmlProperty) -> Option<FitTextSpec> {
    let raw_val = prop.attributes.get("val")?;
    let twips = parse_twips_measure(raw_val)?;
    if twips <= 0 {
        return None;
    }
    let width_pt = Twips(twips.clamp(1, 63_360)).to_points().value() as f32;
    let id = parse_signed_i32_attr(prop, "id");
    Some(FitTextSpec { width_pt, id })
}

fn parse_east_asian_layout_prop(prop: &OoxmlProperty) -> EastAsianLayoutSpec {
    let id = parse_signed_i32_attr(prop, "id");
    let combine = prop
        .attributes
        .get("combine")
        .is_some_and(|raw| on_off_str(raw));
    let combine_brackets = prop
        .attributes
        .get("combineBrackets")
        .and_then(|raw| CombineBrackets::from_wml(raw))
        .unwrap_or(CombineBrackets::None);
    let vert = prop
        .attributes
        .get("vert")
        .is_some_and(|raw| on_off_str(raw));
    let vert_compress = prop
        .attributes
        .get("vertCompress")
        .is_some_and(|raw| on_off_str(raw));
    EastAsianLayoutSpec {
        id,
        combine,
        combine_brackets,
        vert,
        vert_compress,
    }
}

fn parse_i32(raw: &str) -> Option<i32> {
    raw.trim().parse::<i32>().ok()
}

pub(crate) fn parse_twips_measure(raw: &str) -> Option<i32> {
    let trimmed = raw.trim();
    if let Ok(v) = trimmed.parse::<i32>() {
        return Some(v);
    }
    if let Some(pt_str) = trimmed.strip_suffix("pt")
        && let Ok(pt) = pt_str.trim().parse::<f64>()
        && pt.is_finite()
    {
        return Some((pt * 20.0).round() as i32);
    }
    if trimmed.contains('.')
        && let Ok(f) = trimmed.parse::<f64>()
        && f.is_finite()
    {
        return Some(f.round().clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32);
    }
    None
}

pub(crate) fn clamp_pt(pt: f64) -> f64 {
    if !pt.is_finite() || pt <= 0.0 {
        0.0
    } else {
        pt.min(MAX_PARAGRAPH_SPACING_PT)
    }
}

pub(crate) fn clamp_signed_pt(pt: f64) -> f64 {
    if !pt.is_finite() {
        0.0
    } else {
        pt.clamp(-MAX_PARAGRAPH_SPACING_PT, MAX_PARAGRAPH_SPACING_PT)
    }
}

fn hash_props(hasher: &mut Sha256, props: &[OoxmlProperty]) {
    hasher.update((props.len() as u64).to_le_bytes());
    for prop in props {
        hasher.update((prop.local_name.len() as u64).to_le_bytes());
        hasher.update(prop.local_name.as_bytes());
        hasher.update((prop.attributes.len() as u64).to_le_bytes());
        for (k, v) in &prop.attributes {
            hasher.update((k.len() as u64).to_le_bytes());
            hasher.update(k.as_bytes());
            hasher.update((v.len() as u64).to_le_bytes());
            hasher.update(v.as_bytes());
        }
    }
}

fn resolve_line_spacing(
    line_twips: Option<i32>,
    line_rule: Option<LineSpacingRule>,
) -> LineSpacing {
    let Some(tw) = line_twips else {
        return LineSpacing::default();
    };
    let rule = line_rule.unwrap_or(LineSpacingRule::Auto);
    match rule {
        LineSpacingRule::Auto if tw > 0 => LineSpacing {
            rule,
            value: f64::from(tw).min(132.0 * 240.0),
        },
        LineSpacingRule::Exact | LineSpacingRule::AtLeast => {
            let pt = Twips(tw).to_points().value();
            if pt > 0.0 {
                LineSpacing {
                    rule,
                    value: pt.min(132.0 * 12.0),
                }
            } else {
                LineSpacing::default()
            }
        }
        _ => LineSpacing::default(),
    }
}

fn hash_opt_str(hasher: &mut Sha256, value: Option<&str>) {
    match value {
        Some(s) => {
            hasher.update([1u8]);
            hasher.update((s.len() as u64).to_le_bytes());
            hasher.update(s.as_bytes());
        }
        None => hasher.update([0u8]),
    }
}

fn hash_opt_u32(hasher: &mut Sha256, value: Option<u32>) {
    match value {
        Some(v) => {
            hasher.update([1u8]);
            hasher.update(v.to_le_bytes());
        }
        None => hasher.update([0u8]),
    }
}

fn hash_opt_bool(hasher: &mut Sha256, value: Option<bool>) {
    let tag = match value {
        None => 0u8,
        Some(false) => 1u8,
        Some(true) => 2u8,
    };
    hasher.update([tag]);
}

fn hash_border_writes(hasher: &mut Sha256, borders: &[BorderEdgeWrite]) {
    hasher.update((borders.len() as u64).to_le_bytes());
    for b in borders {
        hasher.update([b.edge as u8]);
        hasher.update((b.val.len() as u64).to_le_bytes());
        hasher.update(b.val.as_bytes());
        hash_opt_u32(hasher, b.size_eighths_pt);
        hash_opt_u32(hasher, b.space_pt);
        hash_opt_str(hasher, b.color.as_deref());
        hash_opt_str(hasher, b.theme_color.as_deref());
        hash_opt_str(hasher, b.theme_tint.as_deref());
        hash_opt_str(hasher, b.theme_shade.as_deref());
        hash_opt_bool(hasher, b.shadow);
        hash_opt_bool(hasher, b.frame);
    }
}

fn hash_tab_edits(hasher: &mut Sha256, tabs: &[TabEdit]) {
    hasher.update((tabs.len() as u64).to_le_bytes());
    for t in tabs {
        hasher.update(t.position_twips.to_le_bytes());
        hasher.update([t.alignment as u8, t.leader as u8]);
    }
}

fn hash_opentype_and_vars(
    hasher: &mut Sha256,
    ot: &OpenTypeFeatureSettings,
    vars: &[FontVariationCoord],
) {
    match ot.ligatures {
        None => hasher.update([0u8]),
        Some(lig) => hasher.update([1u8, lig as u8]),
    }
    hasher.update([ot.num_form as u8, ot.num_spacing as u8]);
    hash_opt_bool(hasher, ot.contextual_alternates);
    hasher.update(ot.masked_stylistic_sets().to_le_bytes());
    hasher.update((vars.len() as u64).to_le_bytes());
    for coord in vars {
        hasher.update(coord.tag);
        let clean = if coord.value == 0.0 {
            0.0_f32
        } else {
            coord.value
        };
        hasher.update(clean.to_bits().to_le_bytes());
    }
}

struct Sha256EffectSink<'a>(&'a mut Sha256);

impl EffectHashSink for Sha256EffectSink<'_> {
    fn put_u8(&mut self, v: u8) {
        self.0.update([v]);
    }
    fn put_u32(&mut self, v: u32) {
        self.0.update(v.to_le_bytes());
    }
    fn put_u64(&mut self, v: u64) {
        self.0.update(v.to_le_bytes());
    }
}

fn hash_doc_defaults(hasher: &mut Sha256, defaults: &DocDefaults) {
    hash_props(hasher, &defaults.p_pr);
    hash_border_writes(hasher, &defaults.p_borders);
    hash_tab_edits(hasher, &defaults.tabs);
    hash_props(hasher, &defaults.r_pr);
    hash_opentype_and_vars(hasher, &defaults.opentype, &defaults.variations);
    if let Some(fx) = &defaults.text_effects {
        hasher.update([0xF1]);
        fx.update_hash(&mut Sha256EffectSink(hasher));
    }
}

fn hash_table_border_writes(hasher: &mut Sha256, borders: &[TableBorderWrite]) {
    hasher.update((borders.len() as u64).to_le_bytes());
    for b in borders {
        hasher.update([b.edge as u8]);
        hasher.update((b.val.len() as u64).to_le_bytes());
        hasher.update(b.val.as_bytes());
        hash_opt_u32(hasher, b.size_eighths_pt);
        hash_opt_u32(hasher, b.space_pt);
        hash_opt_str(hasher, b.color.as_deref());
        hash_opt_str(hasher, b.theme_color.as_deref());
        hash_opt_str(hasher, b.theme_tint.as_deref());
        hash_opt_str(hasher, b.theme_shade.as_deref());
        hash_opt_bool(hasher, b.shadow);
        hash_opt_bool(hasher, b.frame);
    }
}

fn hash_partial_margins(hasher: &mut Sha256, mar: &PartialMarginsPt) {
    for side in [mar.top, mar.left, mar.bottom, mar.right] {
        match side {
            Some(v) => {
                hasher.update([1u8]);
                hasher.update(v.to_bits().to_le_bytes());
            }
            None => hasher.update([0u8]),
        }
    }
}

const fn table_style_region_rank(region: TableStyleRegion) -> u8 {
    match region {
        TableStyleRegion::WholeTable => 0,
        TableStyleRegion::FirstRow => 1,
        TableStyleRegion::LastRow => 2,
        TableStyleRegion::FirstCol => 3,
        TableStyleRegion::LastCol => 4,
        TableStyleRegion::Band1Vert => 5,
        TableStyleRegion::Band2Vert => 6,
        TableStyleRegion::Band1Horz => 7,
        TableStyleRegion::Band2Horz => 8,
        TableStyleRegion::NeCell => 9,
        TableStyleRegion::NwCell => 10,
        TableStyleRegion::SeCell => 11,
        TableStyleRegion::SwCell => 12,
    }
}

fn hash_cond_tc_mar(hasher: &mut Sha256, cond_tc_mar: &[(TableStyleRegion, PartialMarginsPt)]) {
    let mut ordered: Vec<(u8, PartialMarginsPt)> = cond_tc_mar
        .iter()
        .map(|(region, mar)| (table_style_region_rank(*region), *mar))
        .collect();
    ordered.sort_by_key(|(rank, _)| *rank);
    hasher.update((ordered.len() as u64).to_le_bytes());
    for (rank, mar) in &ordered {
        hasher.update([*rank]);
        hash_partial_margins(hasher, mar);
    }
}

fn hash_style_entry(hasher: &mut Sha256, id: &str, entry: &StyleEntry) {
    hasher.update((id.len() as u64).to_le_bytes());
    hasher.update(id.as_bytes());
    hasher.update([entry.def.kind as u8, u8::from(entry.def.is_default)]);
    hash_opt_str(hasher, entry.def.based_on.as_deref());
    hash_props(hasher, &entry.def.p_pr);
    hash_border_writes(hasher, &entry.def.p_borders);
    hash_tab_edits(hasher, &entry.tabs);
    hash_opt_str(hasher, entry.num_id.as_deref());
    hash_opt_u32(hasher, entry.ilvl.map(u32::from));
    hash_props(hasher, &entry.def.r_pr);
    hash_opentype_and_vars(hasher, &entry.r_pr_opentype, &entry.r_pr_variations);
    if let Some(fx) = &entry.r_pr_text_effects {
        hasher.update([0xF2]);
        fx.update_hash(&mut Sha256EffectSink(hasher));
    }
    if !entry.cond_r_pr_effects.is_empty() {
        let mut ordered: Vec<(u8, &TextEffectsSpec)> = entry
            .cond_r_pr_effects
            .iter()
            .map(|(reg, fx)| (table_style_region_rank(*reg), fx.as_ref()))
            .collect();
        ordered.sort_by_key(|(rank, _)| *rank);
        hasher.update([0xF3]);
        hasher.update((ordered.len() as u64).to_le_bytes());
        for (rank, fx) in ordered {
            hasher.update([rank]);
            fx.update_hash(&mut Sha256EffectSink(hasher));
        }
    }
    let mut cond_typo: Vec<(u8, &OpenTypeFeatureSettings, &[FontVariationCoord])> = entry
        .cond_r_pr_typo
        .iter()
        .map(|(reg, ot, vars)| (table_style_region_rank(*reg), ot, vars.as_slice()))
        .collect();
    cond_typo.sort_by_key(|(rank, _, _)| *rank);
    hasher.update((cond_typo.len() as u64).to_le_bytes());
    for (rank, ot, vars) in cond_typo {
        hasher.update([rank]);
        hash_opentype_and_vars(hasher, ot, vars);
    }
    hash_props(hasher, &entry.def.tbl_pr);
    hash_table_border_writes(hasher, &entry.def.tbl_borders);
    hash_props(hasher, &entry.def.tr_pr);
    hash_props(hasher, &entry.def.tc_pr);
    hash_table_border_writes(hasher, &entry.def.tc_borders);
    hash_partial_margins(hasher, &entry.table_margins.tbl_cell_mar);
    hash_partial_margins(hasher, &entry.table_margins.tc_mar);
    hash_cond_tc_mar(hasher, &entry.table_margins.cond_tc_mar);
    hasher.update((entry.def.tbl_style_pr.len() as u64).to_le_bytes());
    for cond in &entry.def.tbl_style_pr {
        hasher.update([cond.region as u8]);
        hash_props(hasher, &cond.p_pr);
        hash_props(hasher, &cond.r_pr);
        hash_props(hasher, &cond.tbl_pr);
        hash_table_border_writes(hasher, &cond.tbl_borders);
        hash_props(hasher, &cond.tr_pr);
        hash_props(hasher, &cond.tc_pr);
        hash_table_border_writes(hasher, &cond.tc_borders);
    }
}

/// Normalizes an OOXML `w:lang` / BCP-47 string into canonical `lang` or `lang-REGION` form.
#[must_use]
pub fn normalize_bcp47_tag(raw: &str) -> String {
    LanguageTag::parse(raw).as_str().to_owned()
}

fn is_meaningful_lang_attr(raw: &str) -> bool {
    let trimmed = raw.trim();
    !trimmed.is_empty() && !matches!(trimmed.to_ascii_lowercase().as_str(), "und" | "zxx")
}

fn lang_val_from_r_pr(props: &[OoxmlProperty]) -> Option<&str> {
    props
        .iter()
        .rev()
        .find(|p| p.local_name == "lang")
        .and_then(|p| p.attributes.get("val"))
        .map(String::as_str)
        .filter(|v| is_meaningful_lang_attr(v))
}

/// Resolves the document's main language from `w:docDefaults`, default paragraph style (`Normal`),
/// `docProps/core.xml` `dc:language`, or `"en-US"`.
#[must_use]
pub fn resolve_document_main_language(pkg: &OoxmlPackage) -> String {
    if let Some(styles_root) = styles_part_id(pkg)
        .and_then(|id| pkg.part(&id))
        .map(|p| p.root.as_ref())
    {
        let defaults = parse_doc_defaults(styles_root, &ThemeCatalog::default());
        if let Some(val) = lang_val_from_r_pr(&defaults.r_pr) {
            return normalize_bcp47_tag(val);
        }
    }

    let styles = list_styles(pkg);
    let default_para = styles
        .iter()
        .find(|s| s.kind == StyleKind::Paragraph && s.is_default)
        .or_else(|| {
            styles
                .iter()
                .find(|s| s.kind == StyleKind::Paragraph && s.style_id == "Normal")
        });
    if let Some(style) = default_para
        && let Some(val) = lang_val_from_r_pr(&style.r_pr)
    {
        return normalize_bcp47_tag(val);
    }

    if let Some(core_lang) = read_core_language(pkg)
        && is_meaningful_lang_attr(&core_lang)
    {
        return normalize_bcp47_tag(&core_lang);
    }

    LanguageTag::en_us().as_str().to_owned()
}

/// Builds concise border badge labels (`BR`, `GB`, `DE`) for normalized BCP-47 tags,
/// disambiguating region collisions (e.g. `FR-CH` / `DE-CH`).
#[must_use]
pub fn build_language_short_badges(tags: &[String]) -> BTreeMap<String, String> {
    let mut entries: Vec<(String, String, String)> = Vec::new();
    let mut seen = BTreeSet::new();
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();

    for raw in tags {
        let parsed = LanguageTag::parse(raw);
        let canonical = parsed.as_str().to_owned();
        if !seen.insert(canonical.clone()) {
            continue;
        }
        let lang_upper = parsed.language().to_ascii_uppercase();
        let (default_badge, disambig_badge) = match parsed.region() {
            Some(region) => (region.to_owned(), format!("{lang_upper}-{region}")),
            None => (lang_upper.clone(), lang_upper),
        };
        *counts.entry(default_badge.clone()).or_insert(0) += 1;
        entries.push((canonical, default_badge, disambig_badge));
    }

    let mut out = BTreeMap::new();
    for (canonical, default_badge, disambig_badge) in entries {
        let badge = if counts.get(&default_badge).copied().unwrap_or(0) > 1 {
            disambig_badge
        } else {
            default_badge
        };
        out.insert(canonical, badge);
    }
    out
}

#[cfg(test)]
mod tests {
    use rocx_contracts::NodeId;
    use rocx_store::{NodeKind, OoxmlAttribute, OoxmlElement, PrefixTag, WML_NS, XmlNamespace};

    use super::{
        HighlightColor, LineSpacingRule, ParagraphAlignment, StyleCascade, TableCellStyleContext,
        TableLookFlags, UnderlineStyle, VerticalAlign, clamp_pt, clamp_signed_pt, on_off_str,
        parse_twips_measure,
    };
    use crate::compat::CompatibilityProfile;
    use crate::tests::build_test_pkg;
    use crate::theme::{RgbColor, ThemeCatalog};

    #[test]
    fn style_cascade_handles_cycles_toggle_xor_links_and_missing_styles() {
        let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:docDefaults>
                    <w:rPrDefault><w:rPr><w:rFonts w:ascii="Georgia"/><w:sz w:val="22"/><w:i/></w:rPr></w:rPrDefault>
                    <w:pPrDefault><w:pPr><w:spacing w:after="160" w:line="276" w:lineRule="auto"/></w:pPr></w:pPrDefault>
                </w:docDefaults>
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:name w:val="Normal"/>
                </w:style>
                <w:style w:type="paragraph" w:styleId="ToggleChild">
                    <w:basedOn w:val="Normal"/>
                    <w:rPr><w:b/><w:i/><w:caps/><w:strike/><w:color w:val="123456"/><w:highlight w:val="yellow"/><w:u w:val="double"/><w:vertAlign w:val="superscript"/></w:rPr>
                    <w:pPr><w:jc w:val="both"/><w:spacing w:line="240" w:lineRule="exact"/><w:numPr><w:numId w:val="9"/></w:numPr></w:pPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="CycleA"><w:basedOn w:val="CycleB"/><w:rPr><w:sz w:val="30"/></w:rPr></w:style>
                <w:style w:type="paragraph" w:styleId="CycleB"><w:basedOn w:val="CycleA"/></w:style>
                <w:style w:type="character" w:styleId="NoBoldChar"><w:rPr><w:b/><w:smallCaps/><w:vanish/></w:rPr></w:style>
                <w:style w:type="table" w:styleId="Tbl">
                    <w:tblStylePr w:type="firstRow"><w:rPr><w:color w:val="FFFFFF"/></w:rPr><w:pPr><w:jc w:val="center"/></w:pPr></w:tblStylePr>
                </w:style>
            </w:styles>"#
        );
        let settings = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:defaultTabStop w:val="480"/></w:settings>"#
        );
        let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
        let theme = ThemeCatalog::from_package(&pkg);
        let compat = CompatibilityProfile::from_package(&pkg);
        let cascade = StyleCascade::from_package(&pkg, &theme, &compat);

        assert!((cascade.default_tab_stop_pt() - 24.0).abs() < 1e-6);
        assert_eq!(cascade.style_num_id("ToggleChild"), Some("9"));
        assert_eq!(cascade.style_num_id("CycleA"), None);

        let cyc = cascade.resolve_paragraph(Some("CycleA"), None, None);
        assert!((cyc.default_run_style.font_size_pt - 15.0).abs() < 1e-3);

        let missing = cascade.resolve_paragraph(Some("NoSuchStyle"), None, None);
        assert!(missing.default_run_style.is_italic());

        let child = cascade.resolve_paragraph(Some("ToggleChild"), None, None);
        assert!(child.default_run_style.is_bold());
        assert!(child.default_run_style.is_italic());
        assert!(child.default_run_style.is_caps());
        assert!(child.default_run_style.is_strike());
        assert_eq!(
            child.default_run_style.color,
            Some(RgbColor::new(0x12, 0x34, 0x56))
        );
        assert_eq!(child.default_run_style.highlight, HighlightColor::Yellow);
        assert_eq!(child.default_run_style.underline, UnderlineStyle::Double);
        assert_eq!(
            child.default_run_style.vertical_align,
            VerticalAlign::Superscript
        );
        assert_eq!(child.alignment, ParagraphAlignment::Both);
        assert_eq!(child.line_spacing.rule, LineSpacingRule::Exact);

        let run = cascade.resolve_run(&child.default_run_style, Some("NoBoldChar"), None);
        assert!(!run.is_bold());
        assert!(run.is_small_caps());
        assert!(run.is_vanish());

        let tbl_look = TableLookFlags::from_element(&OoxmlElement {
            id: NodeId(1),
            kind: NodeKind::Generic,
            prefix_tag: PrefixTag::W,
            namespace: XmlNamespace::Wml,
            local_name: std::sync::Arc::from("tblLook"),
            meta: None,
            attributes: Box::new([OoxmlAttribute {
                namespace: XmlNamespace::Wml,
                local_name: std::sync::Arc::from("val"),
                prefix: None,
                value: Box::from("0620"),
            }]),
            children: Box::new([]),
        });
        assert!(tbl_look.first_row && tbl_look.no_h_band && tbl_look.no_v_band);
        let cell_p = cascade.resolve_paragraph(
            None,
            None,
            Some(&TableCellStyleContext {
                table_style_id: Some("Tbl"),
                tbl_look,
                row_index: 0,
                row_count: 2,
                col_index: 0,
                col_count: 1,
            }),
        );
        assert_eq!(cell_p.alignment, ParagraphAlignment::Center);
    }

    #[test]
    fn scalar_helpers_handle_bounds_and_flags() {
        assert!(on_off_str("1"));
        assert!(!on_off_str("0"));
        assert_eq!(parse_twips_measure(" 720 "), Some(720));
        assert_eq!(parse_twips_measure("10803.999999999998"), Some(10804));
        assert_eq!(parse_twips_measure("-108.0"), Some(-108));
        assert_eq!(parse_twips_measure("12.5pt"), Some(250));
        assert_eq!(parse_twips_measure("NaN"), None);
        assert_eq!(parse_twips_measure("inf"), None);
        assert_eq!(parse_twips_measure("99999999999999"), None);
        assert_eq!(parse_twips_measure("bad"), None);
        assert!(clamp_pt(-5.0) >= 0.0);
        assert!(clamp_signed_pt(100_000.0) <= 5000.0);
    }

    #[test]
    fn resolve_document_main_language_follows_priority_chain() {
        use super::{build_language_short_badges, normalize_bcp47_tag, resolve_document_main_language};
        use crate::tests::build_test_pkg_extra;

        let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);

        // 1. docDefaults wins over Normal.
        let styles_defaults = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:docDefaults><w:rPrDefault><w:rPr><w:lang w:val="pt_br"/></w:rPr></w:rPrDefault></w:docDefaults>
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:lang w:val="de-DE"/></w:rPr></w:style>
            </w:styles>"#
        );
        let pkg = build_test_pkg(&doc, &styles_defaults, &settings, None, None);
        assert_eq!(resolve_document_main_language(&pkg), "pt-BR");

        // 2. Default paragraph style wins when docDefaults lacks w:lang.
        let styles_normal = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:docDefaults><w:rPrDefault><w:rPr/></w:rPrDefault></w:docDefaults>
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:lang w:val="fr-FR"/></w:rPr></w:style>
            </w:styles>"#
        );
        let pkg = build_test_pkg(&doc, &styles_normal, &settings, None, None);
        assert_eq!(resolve_document_main_language(&pkg), "fr-FR");

        // 3. Fallback to en-US when neither styles nor core.xml specifies a language.
        let styles_empty = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let pkg_empty = build_test_pkg(&doc, &styles_empty, &settings, None, None);
        assert_eq!(resolve_document_main_language(&pkg_empty), "en-US");

        // 4. core.xml dc:language used when styles have no w:lang.
        let core_xml = format!(
            r#"<cp:coreProperties xmlns:cp="{}" xmlns:dc="{}"><dc:language>es-ES</dc:language></cp:coreProperties>"#,
            rocx_store::CP_NS,
            rocx_store::DC_NS
        );
        let pkg_core = build_test_pkg_extra(
            &doc,
            &styles_empty,
            &settings,
            None,
            None,
            &[crate::tests::ExtraTestPart {
                part_path: "docProps/core.xml",
                content_type: rocx_store::CONTENT_TYPE_CORE_PROPERTIES,
                rel_id: "rIdCore",
                rel_type: rocx_store::REL_TYPE_CORE_PROPERTIES,
                target: "../docProps/core.xml",
                xml: &core_xml,
            }],
        );
        assert_eq!(resolve_document_main_language(&pkg_core), "es-ES");
        assert_eq!(normalize_bcp47_tag("zh_Hans_cn"), "zh-CN");

        // Short badges & collision disambiguation.
        let badges = build_language_short_badges(&[
            "pt-BR".to_owned(),
            "de".to_owned(),
            "fr-CH".to_owned(),
            "de-CH".to_owned(),
        ]);
        assert_eq!(badges.get("pt-BR").map(String::as_str), Some("BR"));
        assert_eq!(badges.get("de").map(String::as_str), Some("DE"));
        assert_eq!(badges.get("fr-CH").map(String::as_str), Some("FR-CH"));
        assert_eq!(badges.get("de-CH").map(String::as_str), Some("DE-CH"));
    }

    #[test]
    fn unresolved_bidi_theme_in_latin_slot_falls_back_to_times_new_roman() {
        let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="MinorBidi">
                    <w:rPr><w:rFonts w:asciiTheme="minorBidi" w:hAnsiTheme="minorBidi"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="MajorBidi">
                    <w:rPr><w:rFonts w:asciiTheme="majorBidi" w:hAnsiTheme="majorBidi"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="ExplicitAscii">
                    <w:rPr><w:rFonts w:asciiTheme="minorBidi" w:ascii="Verdana" w:hAnsi="Verdana"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="MinorHAnsi">
                    <w:rPr><w:rFonts w:asciiTheme="minorHAnsi" w:hAnsiTheme="minorHAnsi"/></w:rPr>
                </w:style>
            </w:styles>"#
        );
        let empty_cs_theme = format!(
            r#"<a:theme xmlns:a="{DML_NS}" name="Office Theme">
                <a:themeElements>
                    <a:fontScheme name="Office">
                        <a:majorFont><a:latin typeface=""/><a:ea typeface=""/><a:cs typeface=""/></a:majorFont>
                        <a:minorFont><a:latin typeface=""/><a:ea typeface=""/><a:cs typeface=""/><a:font script="Arab" typeface="Arial"/></a:minorFont>
                    </a:fontScheme>
                </a:themeElements>
            </a:theme>"#,
            DML_NS = rocx_store::DRAWINGML_NS
        );

        // 1. Unresolved minorBidi / majorBidi with w:bidi="x-none" falls back to Times New Roman;
        // explicit ascii wins; unresolved non-bidi minorHAnsi still clears to None.
        let settings_xnone = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:themeFontLang w:val="en-US" w:bidi="x-none"/></w:settings>"#
        );
        let pkg_unres = build_test_pkg(&doc, &styles, &settings_xnone, Some(&empty_cs_theme), None);
        let cas_unres = StyleCascade::from_package(
            &pkg_unres,
            &ThemeCatalog::from_package(&pkg_unres),
            &CompatibilityProfile::from_package(&pkg_unres),
        );
        assert_eq!(
            cas_unres.resolve_paragraph(Some("MinorBidi"), None, None).default_run_style.font_family.as_deref(),
            Some("Times New Roman")
        );
        assert_eq!(
            cas_unres.resolve_paragraph(Some("MajorBidi"), None, None).default_run_style.font_family.as_deref(),
            Some("Times New Roman")
        );
        assert_eq!(
            cas_unres.resolve_paragraph(Some("ExplicitAscii"), None, None).default_run_style.font_family.as_deref(),
            Some("Verdana")
        );
        assert_eq!(
            cas_unres.resolve_paragraph(Some("MinorHAnsi"), None, None).default_run_style.font_family.as_deref(),
            None
        );

        // 2. Resolved minorBidi via themeFontLang w:bidi="ar-SA" uses the supplemental font ("Arial").
        let settings_ar = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:themeFontLang w:val="en-US" w:bidi="ar-SA"/></w:settings>"#
        );
        let pkg_res = build_test_pkg(&doc, &styles, &settings_ar, Some(&empty_cs_theme), None);
        let cas_res = StyleCascade::from_package(
            &pkg_res,
            &ThemeCatalog::from_package(&pkg_res),
            &CompatibilityProfile::from_package(&pkg_res),
        );
        assert_eq!(
            cas_res.resolve_paragraph(Some("MinorBidi"), None, None).default_run_style.font_family.as_deref(),
            Some("Arial")
        );
    }

    #[test]
    fn text_alignment_aligns_mixed_font_size_runs_vertically() {
        use crate::line_break::{LayoutOptions, layout_document_full};
        use crate::model::BlockBox;
        use crate::tests::bundled_measurer;

        let mk_para = |align: &str| {
            format!(
                r#"<w:p><w:pPr><w:textAlignment w:val="{align}"/></w:pPr>
                    <w:r><w:rPr><w:sz w:val="56"/></w:rPr><w:t>Big</w:t></w:r>
                    <w:r><w:rPr><w:sz w:val="20"/></w:rPr><w:t>small</w:t></w:r>
                </w:p>"#
            )
        };
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                {}
                {}
                {}
                {}
                {}
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#,
            mk_para("auto"),
            mk_para("baseline"),
            mk_para("top"),
            mk_para("center"),
            mk_para("bottom"),
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
        let blocks = &layout.pages[0].columns[0].blocks;
        assert_eq!(blocks.len(), 5);

        let line_runs = |idx: usize| match &blocks[idx] {
            BlockBox::Paragraph(p) => (&p.lines[0], &p.lines[0].runs),
            _ => panic!("expected paragraph"),
        };

        // auto and baseline keep identical baselines for big and small runs.
        let (_, r_auto) = line_runs(0);
        let (_, r_base) = line_runs(1);
        assert!((r_auto[0].baseline_y_pt - r_auto[1].baseline_y_pt).abs() < 0.01);
        assert!((r_base[0].baseline_y_pt - r_base[1].baseline_y_pt).abs() < 0.01);

        // top: top of small run's ascent equals top of big run's ascent.
        let (l_top, r_top) = line_runs(2);
        assert!(
            ((r_top[0].baseline_y_pt - r_top[0].ascent_pt)
                - (r_top[1].baseline_y_pt - r_top[1].ascent_pt))
                .abs()
                < 0.1
        );
        assert!(r_top[1].baseline_y_pt < l_top.baseline_y_pt);

        // center: midpoint of small run equals midpoint of line box.
        let (l_ctr, r_ctr) = line_runs(3);
        let line_mid = l_ctr.baseline_y_pt + (l_ctr.descent_pt - l_ctr.ascent_pt) * 0.5;
        let small_mid = r_ctr[1].baseline_y_pt + (r_ctr[1].descent_pt - r_ctr[1].ascent_pt) * 0.5;
        assert!((line_mid - small_mid).abs() < 0.1);

        // bottom: bottom of small run's descent equals bottom of big run's descent.
        let (l_bot, r_bot) = line_runs(4);
        assert!(
            ((l_bot.baseline_y_pt + l_bot.descent_pt)
                - (r_bot[1].baseline_y_pt + r_bot[1].descent_pt))
                .abs()
                < 0.1
        );
        assert!(r_bot[1].baseline_y_pt > l_bot.baseline_y_pt);
    }

    #[test]
    fn ea_paragraph_run_indents_and_kinsoku_settings_parse_and_cascade() {
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:pPr><w:ind w:leftChars="200" w:firstLineChars="150"/></w:pPr>
                    <w:rPr><w:sz w:val="24"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="TwipsChild">
                    <w:basedOn w:val="Normal"/>
                    <w:pPr><w:ind w:left="720"/><w:topLinePunct/><w:adjustRightInd w:val="0"/></w:pPr>
                    <w:rPr><w:snapToGrid w:val="0"/></w:rPr>
                </w:style>
            </w:styles>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Base</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="TwipsChild"/></w:pPr><w:r><w:t>Child</w:t></w:r></w:p>
                <w:p><w:pPr><w:ind w:start="360" w:startChars="250" w:endChars="100" w:hangingChars="150"/></w:pPr><w:r><w:t>Override</w:t></w:r></w:p>
            </w:body></w:document>"#
        );
        let empty_settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let custom_settings = format!(
            r#"<w:settings xmlns:w="{WML_NS}">
                <w:themeFontLang w:val="en-US" w:eastAsia="ja-JP"/>
                <w:noLineBreaksBefore w:lang="ja-JP" w:val="。、★"/>
                <w:noLineBreaksAfter w:lang="ja-JP" w:val="「☆"/>
            </w:settings>"#
        );

        let pkg_empty = build_test_pkg(&doc, &styles, &empty_settings, None, None);
        let pkg_custom = build_test_pkg(&doc, &styles, &custom_settings, None, None);
        let theme = ThemeCatalog::default();
        let compat_empty = CompatibilityProfile::from_package(&pkg_empty);
        let compat_custom = CompatibilityProfile::from_package(&pkg_custom);
        let c_empty = StyleCascade::from_package(&pkg_empty, &theme, &compat_empty);
        let c_custom = StyleCascade::from_package(&pkg_custom, &theme, &compat_custom);

        assert_ne!(c_empty.cache_token(), c_custom.cache_token());
        assert_eq!(c_custom.default_east_asia_lang(), Some("ja-JP"));
        assert!((c_custom.default_ea_font_size_pt() - 12.0).abs() < 1e-6);
        assert_eq!(
            c_custom
                .kinsoku_settings()
                .start_forbidden_override(super::CjkLocale::JaJp, Some("ja-JP")),
            Some("。、★")
        );
        assert_eq!(
            c_custom
                .kinsoku_settings()
                .end_forbidden_override(super::CjkLocale::JaJp, Some("ja-JP")),
            Some("「☆")
        );

        let p_normal = c_custom.resolve_paragraph(Some("Normal"), None, None);
        assert!(!p_normal.top_line_punct());
        assert!(p_normal.adjust_right_ind());
        assert!(p_normal.default_run_style.snap_to_grid());
        assert!((p_normal.indent_left_pt - 24.0).abs() < 1e-6);
        assert!((p_normal.indent_first_line_pt - 18.0).abs() < 1e-6);

        // Child overriding with twips `left="720"` clears inherited `leftChars="200"` while keeping `firstLineChars="150"`.
        let p_child = c_custom.resolve_paragraph(Some("TwipsChild"), None, None);
        assert!(p_child.top_line_punct());
        assert!(!p_child.adjust_right_ind());
        assert!(!p_child.default_run_style.snap_to_grid());
        assert!((p_child.indent_left_pt - 36.0).abs() < 1e-6);
        assert!((p_child.indent_first_line_pt - 18.0).abs() < 1e-6);

        // Paragraph with startChars overriding start twips and hangingChars overriding inherited firstLineChars.
        let main_part = pkg_custom.main_part();
        let root = main_part.root.as_ref();
        let body = crate::line_break::find_body_element(root).expect("body");
        let p3 = body
            .children
            .iter()
            .filter_map(rocx_store::OoxmlNode::as_element)
            .nth(2)
            .expect("p3");
        let p3_pr = crate::cascade::find_wml_child(p3, "pPr");
        let mut p_override = c_custom.resolve_paragraph(None, p3_pr, None);
        assert!((p_override.indent_left_pt - 30.0).abs() < 1e-6);
        assert!((p_override.indent_right_pt - 12.0).abs() < 1e-6);
        assert!((p_override.indent_hanging_pt - 18.0).abs() < 1e-6);
        assert!((p_override.indent_first_line_pt - 0.0).abs() < 1e-6);

        // Re-applying with a section char_unit of 14.0 pt scales all char-unit indents cleanly.
        p_override.apply_char_unit_indents(14.0);
        assert!((p_override.indent_left_pt - 35.0).abs() < 1e-6);
        assert!((p_override.indent_right_pt - 14.0).abs() < 1e-6);
        assert!((p_override.indent_hanging_pt - 21.0).abs() < 1e-6);
    }

    #[test]
    fn strict_first_and_last_chars_coexists_with_custom_kinsoku_overrides() {
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
        let strict_settings = format!(
            r#"<w:settings xmlns:w="{WML_NS}">
                <w:strictFirstAndLastChars/>
                <w:noLineBreaksBefore w:lang="ja-JP" w:val="。、★"/>
                <w:noLineBreaksAfter w:lang="ja-JP" w:val="「☆"/>
            </w:settings>"#
        );
        let pkg_strict = build_test_pkg(&doc, &styles, &strict_settings, None, None);
        let compat = CompatibilityProfile::from_package(&pkg_strict);
        let c_strict = StyleCascade::from_package(&pkg_strict, &ThemeCatalog::default(), &compat);
        assert!(c_strict.kinsoku_settings().strict_first_and_last_chars);
        assert_eq!(
            c_strict
                .kinsoku_settings()
                .start_forbidden_override(super::CjkLocale::JaJp, Some("ja-JP")),
            Some("。、★")
        );
        assert_eq!(
            c_strict
                .kinsoku_settings()
                .end_forbidden_override(super::CjkLocale::JaJp, Some("ja-JP")),
            Some("「☆")
        );
    }
}
