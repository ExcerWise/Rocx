use super::{
    Arc, EmphasisMark, FontVariationCoord, HalfPoints, HighlightColor, MAX_VARIATION_AXES,
    OoxmlElement, OoxmlProperty, OpenTypeFeatureSettings, OpenTypeNumForm, OpenTypeNumSpacing,
    RUN_EM_MASK, RUN_EM_SHIFT, RUN_FLAG_CS, RUN_FLAG_CS_LANE_APPLIED, RUN_FLAG_DOUBLE_STRIKE,
    RUN_FLAG_EAST_ASIAN_AUTHORED, RUN_FLAG_HAS_LATIN_REF, RUN_FLAG_KERNING_ENABLED,
    RUN_FLAG_NO_PROOF, RUN_FLAG_NO_SNAP_TO_GRID, RUN_FLAG_OPTIONAL_LIGATURES, RUN_FLAG_RTL,
    RUN_FLAG_SPEC_VANISH, RUN_FLAG_WEB_HIDDEN, ResolvedRunStyle, RgbColor, RunAccumulator,
    TextEffectsSpec, ThemeCatalog, ToggleRole, Twips, UnderlineStyle, VerticalAlign, apply_cs_lane,
    on_off_prop, parse_border_from_map, parse_east_asian_layout_prop, parse_fit_text_prop,
    parse_nonneg_u32_attr, parse_positive_u32_attr, parse_signed_i32_attr, parse_w14_text_effects,
    read_rpr_opentype, read_rpr_variations, resolve_font_slot, resolve_shading_full,
    resolve_wml_color_attr, restore_latin_lane, set_flag, toggle_index,
};

impl RunAccumulator {
    pub(super) fn new(optional_ligatures: bool) -> Self {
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

    pub(super) fn from_inherited(inherited: &ResolvedRunStyle) -> Self {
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

    pub(super) fn apply_r_pr_element(&mut self, rpr: &OoxmlElement, theme: &ThemeCatalog) {
        let ot = read_rpr_opentype(rpr);
        let vars = read_rpr_variations(rpr);
        self.apply_typography(ot, &vars);
        if let Some(fx) = parse_w14_text_effects(rpr, theme) {
            self.apply_text_effects(&fx);
        }
    }

    pub(super) fn apply_text_effects(&mut self, higher: &TextEffectsSpec) {
        if higher.is_empty() {
            return;
        }
        match &mut self.text_effects {
            None => self.text_effects = Some(Arc::new(higher.clone())),
            Some(arc) => Arc::make_mut(arc).merge_from(higher),
        }
    }

    pub(super) fn clear_text_fill(&mut self) {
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

    pub(super) fn apply_typography(
        &mut self,
        ot: OpenTypeFeatureSettings,
        vars: &[FontVariationCoord],
    ) {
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

    pub(super) fn apply_level(
        &mut self,
        props: &[OoxmlProperty],
        role: ToggleRole,
        theme: &ThemeCatalog,
    ) {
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

    pub(super) fn apply_non_toggle_prop(&mut self, prop: &OoxmlProperty, theme: &ThemeCatalog) {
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

    pub(super) fn apply_secondary_run_prop(&mut self, prop: &OoxmlProperty, theme: &ThemeCatalog) {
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
                set_flag(
                    &mut self.style.flags,
                    RUN_FLAG_WEB_HIDDEN,
                    on_off_prop(prop),
                );
            }
            "specVanish" => {
                set_flag(
                    &mut self.style.flags,
                    RUN_FLAG_SPEC_VANISH,
                    on_off_prop(prop),
                );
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

    pub(super) fn apply_r_fonts(&mut self, prop: &OoxmlProperty, theme: &ThemeCatalog) {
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
                .any(|tok| {
                    matches!(
                        tok.as_str(),
                        "minorBidi" | "majorBidi" | "+mn-cs" | "+mj-cs"
                    )
                });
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

    pub(super) fn apply_toggles(&mut self, level_toggles: &[Option<bool>; 12], role: ToggleRole) {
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

    pub(super) fn finish(mut self, theme: &ThemeCatalog) -> ResolvedRunStyle {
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
