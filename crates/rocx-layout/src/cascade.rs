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
use crate::text_effects::{
    EffectHashSink, LegacyTextEffects, TextEffectsSpec, parse_w14_text_effects,
};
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
    pub fn start_forbidden_override(
        &self,
        locale: CjkLocale,
        lang_tag: Option<&str>,
    ) -> Option<&str> {
        lookup_kinsoku_list(&self.no_line_breaks_before, locale, lang_tag)
    }

    #[must_use]
    pub fn end_forbidden_override(
        &self,
        locale: CjkLocale,
        lang_tag: Option<&str>,
    ) -> Option<&str> {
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

mod package;

mod secondary_prop;

mod paragraph_accumulator;

mod merge_frame_pr;
use self::merge_frame_pr::{
    active_table_regions, apply_cs_lane, apply_tbl_look_attr, collect_style_xml_extras,
    is_valid_style_id, merge_frame_pr_props, parse_doc_defaults, parse_frame_pr_drop_cap,
    parse_num_pr_element, parse_p_bdr_element, props_have_positive_sz, resolve_font_slot,
    resolve_wml_color_attr, restore_latin_lane, should_drop_legacy_default_run_prop,
    style_id_from_props, update_default_style_id,
};
pub(crate) use self::merge_frame_pr::{
    extract_simple_wml_props, merge_cnf_style_regions, parse_border_from_element,
    parse_border_from_map, parse_tabs_element, read_cnf_style_into, resolve_shading_full,
};

mod hash_style_entry;
pub use self::hash_style_entry::{
    build_language_short_badges, normalize_bcp47_tag, resolve_document_main_language,
};
pub(crate) use self::hash_style_entry::{
    clamp_pt, clamp_signed_pt, effective_p_pr_for_mode, effective_r_pr_for_mode,
    effective_tbl_grid_for_mode, effective_tbl_pr_ex_for_mode, effective_tbl_pr_for_mode,
    effective_tc_pr_for_mode, effective_tc_pr_for_mode_arc, effective_tr_pr_for_mode,
    find_wml_child, last_wml_child, on_off_str, parse_margin_container, parse_twips_measure,
};
use self::hash_style_entry::{
    hash_doc_defaults, hash_kinsoku_settings, hash_opt_str, hash_style_entry, lookup_kinsoku_list,
    on_off_prop, parse_default_tab_stop_pt, parse_east_asian_layout_prop, parse_fit_text_prop,
    parse_i32, parse_kinsoku_settings, parse_nonneg_u32_attr, parse_positive_u32_attr,
    parse_signed_i32_attr, parse_theme_east_asia_lang, resolve_line_spacing, set_flag,
    set_flag_u32, toggle_index,
};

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

#[cfg(test)]
mod tests;
