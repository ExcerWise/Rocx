use super::*;

impl OdfTextStyleSpec {
    pub(in super::super) fn is_empty(&self) -> bool {
        self.font_latin.is_none()
            && self.font_ea.is_none()
            && self.font_cs.is_none()
            && self.font_size_hp.is_none()
            && self.font_size_cs_hp.is_none()
            && self.bold.is_none()
            && self.bold_cs.is_none()
            && self.italic.is_none()
            && self.italic_cs.is_none()
            && self.underline_val.is_none()
            && self.strike.is_none()
            && self.dstrike.is_none()
            && self.vert_align.is_none()
            && self.color.is_none()
            && self.highlight.is_none()
            && self.shading.is_none()
            && self.all_caps.is_none()
            && self.small_caps.is_none()
            && self.letter_spacing_twips.is_none()
            && self.lang_latin.is_none()
            && self.lang_ea.is_none()
            && self.lang_cs.is_none()
            && self.vanish.is_none()
            && self.border.is_none()
            && self.hyphenate.is_none()
            && self.hyphenation_remain_chars.is_none()
            && self.hyphenation_push_chars.is_none()
    }

    pub(in super::super) fn merge_from(&mut self, other: &Self) {
        take_opt_clone(&mut self.font_latin, &other.font_latin);
        take_opt_clone(&mut self.font_ea, &other.font_ea);
        take_opt_clone(&mut self.font_cs, &other.font_cs);
        self.font_size_hp = other.font_size_hp.or(self.font_size_hp);
        self.font_size_cs_hp = other.font_size_cs_hp.or(self.font_size_cs_hp);
        self.bold = other.bold.or(self.bold);
        self.bold_cs = other.bold_cs.or(self.bold_cs);
        self.italic = other.italic.or(self.italic);
        self.italic_cs = other.italic_cs.or(self.italic_cs);
        take_opt_clone(&mut self.underline_val, &other.underline_val);
        take_opt_clone(&mut self.underline_color, &other.underline_color);
        self.strike = other.strike.or(self.strike);
        self.dstrike = other.dstrike.or(self.dstrike);
        take_opt_clone(&mut self.vert_align, &other.vert_align);
        take_opt_clone(&mut self.color, &other.color);
        take_opt_clone(&mut self.highlight, &other.highlight);
        take_opt_clone(&mut self.shading, &other.shading);
        self.all_caps = other.all_caps.or(self.all_caps);
        self.small_caps = other.small_caps.or(self.small_caps);
        self.letter_spacing_twips = other.letter_spacing_twips.or(self.letter_spacing_twips);
        take_opt_clone(&mut self.lang_latin, &other.lang_latin);
        take_opt_clone(&mut self.lang_ea, &other.lang_ea);
        take_opt_clone(&mut self.lang_cs, &other.lang_cs);
        self.vanish = other.vanish.or(self.vanish);
        take_opt_clone(&mut self.border, &other.border);
        self.hyphenate = other.hyphenate.or(self.hyphenate);
        self.hyphenation_remain_chars = other
            .hyphenation_remain_chars
            .or(self.hyphenation_remain_chars);
        self.hyphenation_push_chars = other.hyphenation_push_chars.or(self.hyphenation_push_chars);
    }

    /// Clears any field that is `None` in `other`, preserving only properties present in both.
    pub(in super::super) fn retain_defined_in(&mut self, other: &Self) {
        fn clear_if_none<T>(dst: &mut Option<T>, src: &Option<T>) {
            if src.is_none() {
                *dst = None;
            }
        }
        clear_if_none(&mut self.font_latin, &other.font_latin);
        clear_if_none(&mut self.font_ea, &other.font_ea);
        clear_if_none(&mut self.font_cs, &other.font_cs);
        clear_if_none(&mut self.font_size_hp, &other.font_size_hp);
        clear_if_none(&mut self.font_size_cs_hp, &other.font_size_cs_hp);
        clear_if_none(&mut self.bold, &other.bold);
        clear_if_none(&mut self.bold_cs, &other.bold_cs);
        clear_if_none(&mut self.italic, &other.italic);
        clear_if_none(&mut self.italic_cs, &other.italic_cs);
        clear_if_none(&mut self.underline_val, &other.underline_val);
        clear_if_none(&mut self.underline_color, &other.underline_val);
        clear_if_none(&mut self.strike, &other.strike);
        clear_if_none(&mut self.dstrike, &other.dstrike);
        clear_if_none(&mut self.vert_align, &other.vert_align);
        clear_if_none(&mut self.color, &other.color);
        clear_if_none(&mut self.highlight, &other.highlight);
        clear_if_none(&mut self.shading, &other.shading);
        clear_if_none(&mut self.all_caps, &other.all_caps);
        clear_if_none(&mut self.small_caps, &other.small_caps);
        clear_if_none(&mut self.letter_spacing_twips, &other.letter_spacing_twips);
        clear_if_none(&mut self.lang_latin, &other.lang_latin);
        clear_if_none(&mut self.lang_ea, &other.lang_ea);
        clear_if_none(&mut self.lang_cs, &other.lang_cs);
        clear_if_none(&mut self.vanish, &other.vanish);
        clear_if_none(&mut self.border, &other.border);
        clear_if_none(&mut self.hyphenate, &other.hyphenate);
        clear_if_none(
            &mut self.hyphenation_remain_chars,
            &other.hyphenation_remain_chars,
        );
        clear_if_none(
            &mut self.hyphenation_push_chars,
            &other.hyphenation_push_chars,
        );
    }

    pub(in super::super) fn from_rpr_elem(rpr: &OoxmlElement, theme: &ThemeCatalog) -> Self {
        let mut spec = Self::default();
        for child in child_elements(rpr) {
            if child.namespace != XmlNamespace::Wml {
                continue;
            }
            let attrs = wml_attr_map(child);
            spec.apply_prop(child.local_name.as_ref(), &attrs, theme);
        }
        spec
    }

    pub(in super::super) fn from_props(props: &[OoxmlProperty], theme: &ThemeCatalog) -> Self {
        let mut spec = Self::default();
        for prop in props {
            spec.apply_prop(&prop.local_name, &prop.attributes, theme);
        }
        spec
    }

    pub(super) fn apply_prop(
        &mut self,
        local: &str,
        attrs: &BTreeMap<String, String>,
        theme: &ThemeCatalog,
    ) {
        match local {
            "rFonts" => self.apply_rfonts_attrs(attrs, theme),
            "sz" => {
                if let Some(hp) = attrs.get("val").and_then(|v| v.trim().parse::<u32>().ok()) {
                    self.font_size_hp = Some(hp.clamp(2, 1440));
                }
            }
            "szCs" => {
                if let Some(hp) = attrs.get("val").and_then(|v| v.trim().parse::<u32>().ok()) {
                    self.font_size_cs_hp = Some(hp.clamp(2, 1440));
                }
            }
            "b" => self.bold = Some(attr_on_off(attrs)),
            "bCs" => self.bold_cs = Some(attr_on_off(attrs)),
            "i" => self.italic = Some(attr_on_off(attrs)),
            "iCs" => self.italic_cs = Some(attr_on_off(attrs)),
            "caps" => self.all_caps = Some(attr_on_off(attrs)),
            "smallCaps" => self.small_caps = Some(attr_on_off(attrs)),
            "strike" => self.strike = Some(attr_on_off(attrs)),
            "dstrike" => self.dstrike = Some(attr_on_off(attrs)),
            "vanish" => self.vanish = Some(attr_on_off(attrs)),
            "color" => {
                self.color = resolve_wml_color_from_map(attrs, theme);
            }
            "u" => {
                let val = attrs.get("val").map(String::as_str).unwrap_or("single");
                self.underline_val = Some(val.to_owned());
                self.underline_color = resolve_wml_color_attr_key(attrs, "color", theme);
            }
            "highlight" => {
                if let Some(v) = attrs.get("val") {
                    self.highlight = Some(v.clone());
                }
            }
            "shd" => {
                self.shading = resolve_shading_from_map(attrs, theme);
            }
            "vertAlign" => {
                if let Some(v) = attrs.get("val") {
                    self.vert_align = Some(v.clone());
                }
            }
            "spacing" => {
                if let Some(tw) = attrs.get("val").and_then(|v| v.trim().parse::<i32>().ok()) {
                    self.letter_spacing_twips = Some(tw);
                }
            }
            "lang" => {
                self.lang_latin = attrs.get("val").cloned();
                self.lang_ea = attrs.get("eastAsia").cloned();
                self.lang_cs = attrs.get("bidi").cloned();
            }
            "bdr" => {
                if let Some(val) = attrs.get("val") {
                    let sz = attrs.get("sz").and_then(|v| v.trim().parse::<u32>().ok());
                    let col = resolve_wml_color_attr_key(attrs, "color", theme);
                    self.border = Some(format_odf_border(val, sz, col.as_deref()));
                }
            }
            _ => {}
        }
    }

    pub(super) fn apply_rfonts_attrs(
        &mut self,
        attrs: &BTreeMap<String, String>,
        theme: &ThemeCatalog,
    ) {
        if let Some(f) = resolve_font_slot(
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
        }) {
            self.font_latin = Some(f.to_owned());
        }
        if let Some(ea) = resolve_font_slot(
            attrs.get("eastAsiaTheme").map(String::as_str),
            attrs.get("eastAsia").map(String::as_str),
            theme,
        ) {
            self.font_ea = Some(ea.to_owned());
        }
        if let Some(cs) = resolve_font_slot(
            attrs.get("cstheme").map(String::as_str),
            attrs.get("cs").map(String::as_str),
            theme,
        ) {
            self.font_cs = Some(cs.to_owned());
        }
    }

    pub(in super::super) fn write_xml(
        &self,
        out: &mut String,
        fonts: &mut BTreeSet<String>,
        warnings: &mut WarningCollector,
    ) -> Result<(), IoError> {
        if self.is_empty() {
            return Ok(());
        }
        let mut attrs = String::new();
        self.write_font_attrs(&mut attrs, fonts, warnings)?;
        self.write_decor_attrs(&mut attrs, warnings)?;
        self.write_lang_attrs(&mut attrs, warnings)?;
        if !attrs.is_empty() {
            let _ = write!(out, "<style:text-properties{attrs}/>");
        }
        Ok(())
    }

    pub(super) fn write_font_attrs(
        &self,
        attrs: &mut String,
        fonts: &mut BTreeSet<String>,
        warnings: &mut WarningCollector,
    ) -> Result<(), IoError> {
        if let Some(f) = &self.font_latin {
            fonts.insert(f.clone());
            let esc = esc_attr(f, warnings)?;
            let _ = write!(attrs, r#" style:font-name="{esc}""#);
        }
        if let Some(ea) = &self.font_ea {
            fonts.insert(ea.clone());
            let esc = esc_attr(ea, warnings)?;
            let _ = write!(attrs, r#" style:font-name-asian="{esc}""#);
        }
        if let Some(cs) = &self.font_cs {
            fonts.insert(cs.clone());
            let esc = esc_attr(cs, warnings)?;
            let _ = write!(attrs, r#" style:font-name-complex="{esc}""#);
        }
        if let Some(hp) = self.font_size_hp {
            let pt = half_points_to_odf_pt(hp);
            let _ = write!(attrs, r#" fo:font-size="{pt}""#);
        }
        if let Some(hp_cs) = self.font_size_cs_hp {
            let pt = half_points_to_odf_pt(hp_cs);
            let _ = write!(attrs, r#" style:font-size-complex="{pt}""#);
        }
        if let Some(b) = self.bold {
            let _ = write!(
                attrs,
                r#" fo:font-weight="{}""#,
                if b { "bold" } else { "normal" }
            );
        }
        if let Some(b_cs) = self.bold_cs {
            let _ = write!(
                attrs,
                r#" style:font-weight-complex="{}""#,
                if b_cs { "bold" } else { "normal" }
            );
        }
        if let Some(i) = self.italic {
            let _ = write!(
                attrs,
                r#" fo:font-style="{}""#,
                if i { "italic" } else { "normal" }
            );
        }
        if let Some(i_cs) = self.italic_cs {
            let _ = write!(
                attrs,
                r#" style:font-style-complex="{}""#,
                if i_cs { "italic" } else { "normal" }
            );
        }
        Ok(())
    }

    pub(super) fn write_decor_attrs(
        &self,
        attrs: &mut String,
        warnings: &mut WarningCollector,
    ) -> Result<(), IoError> {
        if let Some(ul) = &self.underline_val {
            let spec = ooxml_underline_to_odf(ul);
            let _ = write!(attrs, r#" style:text-underline-style="{}""#, spec.style);
            if let Some(lt) = spec.line_type {
                let _ = write!(attrs, r#" style:text-underline-type="{lt}""#);
            }
            if let Some(w) = spec.width {
                let _ = write!(attrs, r#" style:text-underline-width="{w}""#);
            }
            if spec.skip_whitespace {
                attrs.push_str(r#" style:text-underline-mode="skip-white-space""#);
            }
            if let Some(uc) = &self.underline_color
                && let Some(odf_col) = ooxml_color_to_odf(uc).filter(|c| c != "transparent")
            {
                let _ = write!(attrs, r#" style:text-underline-color="{odf_col}""#);
            }
        }
        self.write_strike_and_pos_attrs(attrs, warnings)
    }

    pub(super) fn write_strike_and_pos_attrs(
        &self,
        attrs: &mut String,
        warnings: &mut WarningCollector,
    ) -> Result<(), IoError> {
        if self.dstrike == Some(true) {
            attrs.push_str(
                r#" style:text-line-through-style="solid" style:text-line-through-type="double""#,
            );
        } else if let Some(st) = self.strike {
            if st {
                attrs.push_str(
                    r#" style:text-line-through-style="solid" style:text-line-through-type="single""#,
                );
            } else if self.dstrike == Some(false) || self.dstrike.is_none() {
                attrs.push_str(r#" style:text-line-through-style="none""#);
            }
        }
        if let Some(va) = self.vert_align.as_deref() {
            match va {
                "superscript" => attrs.push_str(r#" style:text-position="super 58%""#),
                "subscript" => attrs.push_str(r#" style:text-position="sub 58%""#),
                "baseline" => attrs.push_str(r#" style:text-position="0%""#),
                _ => {}
            }
        }
        if let Some(col) = &self.color
            && let Some(odf) = ooxml_color_to_odf(col)
            && odf != "transparent"
        {
            let _ = write!(attrs, r#" fo:color="{odf}""#);
        }
        if let Some(hl) = &self.highlight {
            if hl.eq_ignore_ascii_case("none") {
                attrs.push_str(r#" fo:background-color="transparent""#);
            } else if let Some(hex) = ooxml_highlight_to_rgb_hex(hl) {
                let _ = write!(attrs, r#" fo:background-color="{hex}""#);
            }
        } else if let Some(shd) = &self.shading
            && let Some(odf) = ooxml_color_to_odf(shd)
        {
            let _ = write!(attrs, r#" fo:background-color="{odf}""#);
        }
        if let Some(caps) = self.all_caps {
            let _ = write!(
                attrs,
                r#" fo:text-transform="{}""#,
                if caps { "uppercase" } else { "none" }
            );
        }
        if let Some(sc) = self.small_caps {
            let _ = write!(
                attrs,
                r#" fo:font-variant="{}""#,
                if sc { "small-caps" } else { "normal" }
            );
        }
        if let Some(sp) = self.letter_spacing_twips {
            let val = if sp == 0 {
                "normal".to_owned()
            } else {
                twips_to_odf_pt(sp)
            };
            let _ = write!(attrs, r#" fo:letter-spacing="{val}""#);
        }
        if let Some(vanish) = self.vanish {
            let _ = write!(
                attrs,
                r#" text:display="{}""#,
                if vanish { "none" } else { "true" }
            );
        }
        if let Some(bdr) = &self.border {
            let esc = esc_attr(bdr, warnings)?;
            let _ = write!(attrs, r#" fo:border="{esc}""#);
        }
        if let Some(hyph) = self.hyphenate {
            let _ = write!(attrs, r#" fo:hyphenate="{hyph}""#);
        }
        if let Some(rem) = self.hyphenation_remain_chars {
            let _ = write!(attrs, r#" fo:hyphenation-remain-char-count="{rem}""#);
        }
        if let Some(push) = self.hyphenation_push_chars {
            let _ = write!(attrs, r#" fo:hyphenation-push-char-count="{push}""#);
        }
        Ok(())
    }

    pub(super) fn write_lang_attrs(
        &self,
        attrs: &mut String,
        warnings: &mut WarningCollector,
    ) -> Result<(), IoError> {
        write_bcp47_odf(
            attrs,
            self.lang_latin.as_deref(),
            ("fo:language", "fo:country"),
            warnings,
        )?;
        write_bcp47_odf(
            attrs,
            self.lang_ea.as_deref(),
            ("style:language-asian", "style:country-asian"),
            warnings,
        )?;
        write_bcp47_odf(
            attrs,
            self.lang_cs.as_deref(),
            ("style:language-complex", "style:country-complex"),
            warnings,
        )
    }
}
