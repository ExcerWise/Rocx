use super::{
    Arc, EastAsianLayoutSpec, EmphasisMark, FitTextSpec, FontVariationCoord, HighlightColor,
    LegacyTextEffects, OpenTypeFeatureSettings, RUN_EM_MASK, RUN_EM_SHIFT, RUN_FLAG_CS,
    RUN_FLAG_DOUBLE_STRIKE, RUN_FLAG_EAST_ASIAN_AUTHORED, RUN_FLAG_KERNING_ENABLED,
    RUN_FLAG_NO_PROOF, RUN_FLAG_NO_SNAP_TO_GRID, RUN_FLAG_OPTIONAL_LIGATURES, RUN_FLAG_RTL,
    RUN_FLAG_SPEC_VANISH, RUN_FLAG_WEB_HIDDEN, ResolvedBorderEdge, RgbColor, ShadingPatternSpec,
    TOGGLE_BIT_B, TOGGLE_BIT_B_CS, TOGGLE_BIT_CAPS, TOGGLE_BIT_EMBOSS, TOGGLE_BIT_I,
    TOGGLE_BIT_I_CS, TOGGLE_BIT_IMPRINT, TOGGLE_BIT_OUTLINE, TOGGLE_BIT_SHADOW,
    TOGGLE_BIT_SMALL_CAPS, TOGGLE_BIT_STRIKE, TOGGLE_BIT_VANISH, TextEffectsSpec, UnderlineStyle,
    VerticalAlign,
};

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
    pub(super) toggle_values: u16,
    pub(super) toggle_forced: u16,
    pub(super) flags: u16,
    pub underline: UnderlineStyle,
    pub highlight: HighlightColor,
    pub vertical_align: VerticalAlign,
    pub(super) extras: Option<Arc<RunStyleExtras>>,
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
