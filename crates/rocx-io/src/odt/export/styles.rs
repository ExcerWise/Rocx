//! ODF style catalog, theme color/font resolution, named style mapping, and property serialization.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use rocx_contracts::{DropCapSpec, HyphenationSettings, ImportWarning, ImportWarningKind};
use rocx_layout::{CompatibilityProfile, StyleCascade, ThemeCatalog};
use rocx_store::{
    BorderEdgeName, BorderEdgeWrite, MAX_STYLE_CHAIN_DEPTH, OoxmlElement, OoxmlPackage,
    OoxmlProperty, StyleDefinition, StyleKind, WarningCollector, XmlNamespace, list_styles,
    read_hyphenation_settings, settings_part_id, styles_part_id,
};

use crate::IoError;
use crate::limits::MAX_ODT_STYLES;
use crate::odt::export::xml::{
    child_elements, esc_attr, find_wml_child, parse_wml_i32, parse_wml_u32, sanitize_odf_ncname,
    str_on_off,
};
use crate::odt::package::{
    ODF_DC_NS, ODF_DRAW_NS, ODF_FO_NS, ODF_LOEXT_NS, ODF_META_NS, ODF_NUMBER_NS, ODF_OFFICE_NS,
    ODF_STYLE_NS, ODF_SVG_NS, ODF_TABLE_NS, ODF_TEXT_NS, ODF_XLINK_NS,
};
use crate::odt::styles::{OdtDropCap, OdtDropCapMode};
use crate::odt::units::{
    format_odf_border, format_odf_length, half_points_to_odf_pt, ooxml_align_to_odf,
    ooxml_color_to_odf, ooxml_highlight_to_rgb_hex, ooxml_num_format_to_odf,
    ooxml_underline_to_odf, twips_to_odf_pt,
};

/// ODF style scope isolating `content.xml` automatic styles from `styles.xml` automatic styles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum ExportStyleScope {
    Content,
    MasterHeaderFooter,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct AutoStyleKey {
    family: &'static str,
    parent_style: String,
    master_page: String,
    list_style: String,
    inner_xml: String,
}

#[derive(Debug, Clone)]
struct AutoStyleEntry {
    name: String,
    family: &'static str,
    parent_style: Option<String>,
    master_page: Option<String>,
    list_style: Option<String>,
    inner_xml: String,
}

/// Deterministic automatic-style registry for a single ODF XML scope (`content.xml` or `styles.xml`).
#[derive(Debug, Default)]
pub(super) struct AutoStyleScope {
    dedup: BTreeMap<AutoStyleKey, String>,
    entries: Vec<AutoStyleEntry>,
    counters: BTreeMap<&'static str, u32>,
    pub(super) page_layouts: Vec<(String, String)>,
}

impl AutoStyleScope {
    fn next_name(&mut self, prefix: &'static str) -> String {
        let count = self.counters.entry(prefix).or_insert(0);
        *count = count.saturating_add(1);
        format!("{prefix}{count}")
    }

    pub(super) fn register(
        &mut self,
        family: &'static str,
        prefix: &'static str,
        parent_style: Option<&str>,
        master_page: Option<&str>,
        list_style: Option<&str>,
        inner_xml: String,
    ) -> Result<String, IoError> {
        let key = AutoStyleKey {
            family,
            parent_style: parent_style.unwrap_or_default().to_owned(),
            master_page: master_page.unwrap_or_default().to_owned(),
            list_style: list_style.unwrap_or_default().to_owned(),
            inner_xml: inner_xml.clone(),
        };
        if let Some(existing) = self.dedup.get(&key) {
            return Ok(existing.clone());
        }
        if self.entries.len() >= MAX_ODT_STYLES {
            return Err(IoError::LimitExceeded(format!(
                "ODT automatic styles exceeded MAX_ODT_STYLES ({MAX_ODT_STYLES})"
            )));
        }
        let name = self.next_name(prefix);
        self.dedup.insert(key, name.clone());
        self.entries.push(AutoStyleEntry {
            name: name.clone(),
            family,
            parent_style: parent_style.filter(|s| !s.is_empty()).map(str::to_owned),
            master_page: master_page.filter(|s| !s.is_empty()).map(str::to_owned),
            list_style: list_style.filter(|s| !s.is_empty()).map(str::to_owned),
            inner_xml,
        });
        Ok(name)
    }

    pub(super) fn write_automatic_styles_xml(
        &self,
        out: &mut String,
        warnings: &mut WarningCollector,
    ) -> Result<(), IoError> {
        out.push_str("<office:automatic-styles>");
        for (pl_name, pl_xml) in &self.page_layouts {
            let esc_pl = esc_attr(pl_name, warnings)?;
            let _ = write!(
                out,
                r#"<style:page-layout style:name="{esc_pl}">{pl_xml}</style:page-layout>"#
            );
        }
        for entry in &self.entries {
            let esc_name = esc_attr(&entry.name, warnings)?;
            let _ = write!(
                out,
                r#"<style:style style:name="{esc_name}" style:family="{}""#,
                entry.family
            );
            if let Some(parent) = &entry.parent_style {
                let esc_p = esc_attr(parent, warnings)?;
                let _ = write!(out, r#" style:parent-style-name="{esc_p}""#);
            }
            if let Some(mp) = &entry.master_page {
                let esc_mp = esc_attr(mp, warnings)?;
                let _ = write!(out, r#" style:master-page-name="{esc_mp}""#);
            }
            if let Some(ls) = &entry.list_style {
                let esc_ls = esc_attr(ls, warnings)?;
                let _ = write!(out, r#" style:list-style-name="{esc_ls}""#);
            }
            if entry.inner_xml.is_empty() {
                out.push_str("/>");
            } else {
                let _ = write!(out, ">{}</style:style>", entry.inner_xml);
            }
        }
        out.push_str("</office:automatic-styles>");
        Ok(())
    }
}

/// Extracted ODF `<style:text-properties>` attributes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct OdfTextStyleSpec {
    pub(super) font_latin: Option<String>,
    pub(super) font_ea: Option<String>,
    pub(super) font_cs: Option<String>,
    pub(super) font_size_hp: Option<u32>,
    pub(super) font_size_cs_hp: Option<u32>,
    pub(super) bold: Option<bool>,
    pub(super) bold_cs: Option<bool>,
    pub(super) italic: Option<bool>,
    pub(super) italic_cs: Option<bool>,
    pub(super) underline_val: Option<String>,
    pub(super) underline_color: Option<String>,
    pub(super) strike: Option<bool>,
    pub(super) dstrike: Option<bool>,
    pub(super) vert_align: Option<String>,
    pub(super) color: Option<String>,
    pub(super) highlight: Option<String>,
    pub(super) shading: Option<String>,
    pub(super) all_caps: Option<bool>,
    pub(super) small_caps: Option<bool>,
    pub(super) letter_spacing_twips: Option<i32>,
    pub(super) lang_latin: Option<String>,
    pub(super) lang_ea: Option<String>,
    pub(super) lang_cs: Option<String>,
    pub(super) vanish: Option<bool>,
    pub(super) border: Option<String>,
    pub(super) hyphenate: Option<bool>,
    pub(super) hyphenation_remain_chars: Option<u8>,
    pub(super) hyphenation_push_chars: Option<u8>,
}

fn take_opt_clone<T: Clone>(dst: &mut Option<T>, src: &Option<T>) {
    if src.is_some() {
        dst.clone_from(src);
    }
}

impl OdfTextStyleSpec {
    pub(super) fn is_empty(&self) -> bool {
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

    pub(super) fn merge_from(&mut self, other: &Self) {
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
    pub(super) fn retain_defined_in(&mut self, other: &Self) {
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

    pub(super) fn from_rpr_elem(rpr: &OoxmlElement, theme: &ThemeCatalog) -> Self {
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

    pub(super) fn from_props(props: &[OoxmlProperty], theme: &ThemeCatalog) -> Self {
        let mut spec = Self::default();
        for prop in props {
            spec.apply_prop(&prop.local_name, &prop.attributes, theme);
        }
        spec
    }

    fn apply_prop(&mut self, local: &str, attrs: &BTreeMap<String, String>, theme: &ThemeCatalog) {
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

    fn apply_rfonts_attrs(&mut self, attrs: &BTreeMap<String, String>, theme: &ThemeCatalog) {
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

    pub(super) fn write_xml(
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

    fn write_font_attrs(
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

    fn write_decor_attrs(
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

    fn write_strike_and_pos_attrs(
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

    fn write_lang_attrs(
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

fn write_bcp47_odf(
    out: &mut String,
    tag: Option<&str>,
    attr_names: (&str, &str),
    warnings: &mut WarningCollector,
) -> Result<(), IoError> {
    let Some(raw) = tag.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    let mut parts = raw.split('-');
    let Some(lang) = parts.next().filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    let esc_l = esc_attr(lang, warnings)?;
    let _ = write!(out, r#" {}="{esc_l}""#, attr_names.0);
    if let Some(country) = parts.next().filter(|s| s.len() == 2 || s.len() == 3) {
        let esc_c = esc_attr(country, warnings)?;
        let _ = write!(out, r#" {}="{esc_c}""#, attr_names.1);
    }
    Ok(())
}

/// Extracted ODF `<style:paragraph-properties>` attributes.
#[derive(Debug, Clone, Default)]
pub(super) struct OdfParaStyleSpec {
    pub(super) align: Option<&'static str>,
    pub(super) line_height_attr: Option<(&'static str, String)>,
    pub(super) space_before_twips: Option<i32>,
    pub(super) space_after_twips: Option<i32>,
    pub(super) indent_left_twips: Option<i32>,
    pub(super) indent_right_twips: Option<i32>,
    pub(super) text_indent_twips: Option<i32>,
    pub(super) borders: [Option<String>; 4],
    pub(super) paddings_pt: [Option<u32>; 4],
    pub(super) shading: Option<String>,
    pub(super) keep_next: Option<bool>,
    pub(super) keep_lines: Option<bool>,
    pub(super) break_before_page: Option<bool>,
    pub(super) break_after_page: Option<bool>,
    pub(super) widow_control: Option<bool>,
    pub(super) bidi: Option<bool>,
    pub(super) page_number: Option<u32>,
    pub(super) default_tab_stop_twips: Option<i32>,
    pub(super) tab_stops: Vec<OdfTabStopOut>,
    pub(super) num_id: Option<String>,
    pub(super) ilvl: Option<u8>,
    pub(super) outline_lvl: Option<u8>,
    pub(super) drop_cap: Option<OdtDropCap>,
    pub(super) suppress_line_numbers: Option<bool>,
    pub(super) suppress_auto_hyphens: Option<bool>,
    pub(super) hyphenation_ladder_count: Option<u16>,
}

#[derive(Debug, Clone)]
pub(super) struct OdfTabStopOut {
    pub(super) pos_twips: i32,
    pub(super) align: &'static str,
    pub(super) leader: Option<&'static str>,
}

impl OdfParaStyleSpec {
    pub(super) fn from_ppr_elem(
        ppr: &OoxmlElement,
        theme: &ThemeCatalog,
        include_num_pr: bool,
    ) -> Self {
        let mut spec = Self::default();
        for child in child_elements(ppr) {
            if child.namespace != XmlNamespace::Wml {
                continue;
            }
            match child.local_name.as_ref() {
                "pBdr" => spec.apply_pbdr_elem(child, theme),
                "tabs" => spec.apply_tabs_elem(child),
                "framePr" => spec.apply_frame_pr_elem(child),
                "numPr" if include_num_pr => {
                    if let Some(nid) =
                        find_wml_child(child, "numId").and_then(|e| e.wml_attr("val"))
                    {
                        spec.num_id = Some(nid.to_owned());
                    }
                    if let Some(lvl) = find_wml_child(child, "ilvl")
                        .and_then(|e| parse_wml_u32(e, "val"))
                        .filter(|&v| v <= 8)
                    {
                        spec.ilvl = Some(lvl as u8);
                    }
                }
                local => {
                    let attrs = wml_attr_map(child);
                    spec.apply_simple_prop(local, &attrs, theme);
                }
            }
        }
        spec
    }

    pub(super) fn from_props(
        props: &[OoxmlProperty],
        p_borders: &[BorderEdgeWrite],
        tabs: &[OdfTabStopOut],
        theme: &ThemeCatalog,
    ) -> Self {
        let mut spec = Self::default();
        for prop in props {
            spec.apply_simple_prop(&prop.local_name, &prop.attributes, theme);
        }
        for b in p_borders {
            let idx = match b.edge {
                BorderEdgeName::Top => 0,
                BorderEdgeName::Left => 1,
                BorderEdgeName::Bottom => 2,
                BorderEdgeName::Right => 3,
                BorderEdgeName::Between | BorderEdgeName::Bar => continue,
            };
            let col = b
                .theme_color
                .as_deref()
                .and_then(|tc| {
                    theme.resolve_color_with_modifiers(
                        tc,
                        b.theme_tint.as_deref(),
                        b.theme_shade.as_deref(),
                    )
                })
                .map(|rgb| rgb.to_hex())
                .or_else(|| b.color.clone());
            spec.borders[idx] = Some(format_odf_border(&b.val, b.size_eighths_pt, col.as_deref()));
            if let Some(sp) = b.space_pt {
                spec.paddings_pt[idx] = Some(sp);
            }
        }
        spec.tab_stops.extend_from_slice(tabs);
        spec
    }

    pub(super) fn merge_from(&mut self, other: &Self) {
        self.align = other.align.or(self.align);
        take_opt_clone(&mut self.line_height_attr, &other.line_height_attr);
        self.space_before_twips = other.space_before_twips.or(self.space_before_twips);
        self.space_after_twips = other.space_after_twips.or(self.space_after_twips);
        self.indent_left_twips = other.indent_left_twips.or(self.indent_left_twips);
        self.indent_right_twips = other.indent_right_twips.or(self.indent_right_twips);
        self.text_indent_twips = other.text_indent_twips.or(self.text_indent_twips);
        for i in 0..4 {
            take_opt_clone(&mut self.borders[i], &other.borders[i]);
            self.paddings_pt[i] = other.paddings_pt[i].or(self.paddings_pt[i]);
        }
        take_opt_clone(&mut self.shading, &other.shading);
        self.keep_next = other.keep_next.or(self.keep_next);
        self.keep_lines = other.keep_lines.or(self.keep_lines);
        self.break_before_page = other.break_before_page.or(self.break_before_page);
        self.break_after_page = other.break_after_page.or(self.break_after_page);
        self.widow_control = other.widow_control.or(self.widow_control);
        self.bidi = other.bidi.or(self.bidi);
        self.page_number = other.page_number.or(self.page_number);
        self.default_tab_stop_twips = other.default_tab_stop_twips.or(self.default_tab_stop_twips);
        if !other.tab_stops.is_empty() {
            self.tab_stops.clone_from(&other.tab_stops);
        }
        self.outline_lvl = other.outline_lvl.or(self.outline_lvl);
        take_opt_clone(&mut self.drop_cap, &other.drop_cap);
        self.suppress_line_numbers = other.suppress_line_numbers.or(self.suppress_line_numbers);
        self.suppress_auto_hyphens = other.suppress_auto_hyphens.or(self.suppress_auto_hyphens);
        self.hyphenation_ladder_count = other
            .hyphenation_ladder_count
            .or(self.hyphenation_ladder_count);
    }

    fn apply_frame_pr_elem(&mut self, frame_pr: &OoxmlElement) {
        let mode = match frame_pr.wml_attr("dropCap") {
            Some("drop") => OdtDropCapMode::Dropped,
            Some("margin") => OdtDropCapMode::InMargin,
            _ => return,
        };
        let lines = parse_wml_i32(frame_pr, "lines")
            .unwrap_or(i32::from(DropCapSpec::DEFAULT_LINES))
            .clamp(
                i32::from(DropCapSpec::MIN_LINES),
                i32::from(DropCapSpec::MAX_LINES),
            ) as u8;
        let distance_twips = parse_wml_i32(frame_pr, "hSpace")
            .or_else(|| parse_wml_i32(frame_pr, "space"))
            .unwrap_or(0)
            .clamp(0, DropCapSpec::MAX_DISTANCE_TWIPS);
        let char_count = parse_wml_i32(frame_pr, "count")
            .unwrap_or(i32::from(DropCapSpec::MIN_CHARS))
            .clamp(
                i32::from(DropCapSpec::MIN_CHARS),
                i32::from(DropCapSpec::MAX_CHARS),
            ) as u8;
        self.drop_cap = Some(OdtDropCap {
            mode,
            lines,
            char_count,
            whole_word: false,
            distance_twips,
            style_name: None,
            font_family: None,
        });
    }

    fn apply_simple_prop(
        &mut self,
        local: &str,
        attrs: &BTreeMap<String, String>,
        theme: &ThemeCatalog,
    ) {
        match local {
            "jc" => {
                if let Some(val) = attrs.get("val") {
                    self.align = ooxml_align_to_odf(val);
                }
            }
            "spacing" => self.apply_spacing_attrs(attrs),
            "ind" => self.apply_ind_attrs(attrs),
            "shd" => self.shading = resolve_shading_from_map(attrs, theme),
            "keepNext" => self.keep_next = Some(attr_on_off(attrs)),
            "keepLines" => self.keep_lines = Some(attr_on_off(attrs)),
            "pageBreakBefore" => self.break_before_page = Some(attr_on_off(attrs)),
            "widowControl" => self.widow_control = Some(attr_on_off(attrs)),
            "bidi" => self.bidi = Some(attr_on_off(attrs)),
            "suppressLineNumbers" => self.suppress_line_numbers = Some(attr_on_off(attrs)),
            "suppressAutoHyphens" => self.suppress_auto_hyphens = Some(attr_on_off(attrs)),
            "outlineLvl" => {
                if let Some(lvl) = attrs.get("val").and_then(|v| v.trim().parse::<u8>().ok()) {
                    self.outline_lvl = if lvl <= 8 { Some(lvl) } else { None };
                }
            }
            _ => {}
        }
    }

    fn apply_spacing_attrs(&mut self, attrs: &BTreeMap<String, String>) {
        if let Some(tw) = attrs
            .get("before")
            .and_then(|v| v.trim().parse::<i32>().ok())
        {
            self.space_before_twips = Some(tw.max(0));
        } else if attrs
            .get("beforeAutospacing")
            .is_some_and(|v| str_on_off(v))
        {
            self.space_before_twips = Some(280);
        }
        if let Some(tw) = attrs
            .get("after")
            .and_then(|v| v.trim().parse::<i32>().ok())
        {
            self.space_after_twips = Some(tw.max(0));
        } else if attrs.get("afterAutospacing").is_some_and(|v| str_on_off(v)) {
            self.space_after_twips = Some(280);
        }
        if let Some(line) = attrs.get("line").and_then(|v| v.trim().parse::<i32>().ok())
            && line > 0
        {
            let rule = attrs.get("lineRule").map(String::as_str).unwrap_or("auto");
            self.line_height_attr = match rule {
                "exact" => Some(("fo:line-height", twips_to_odf_pt(line))),
                "atLeast" => Some(("style:line-height-at-least", twips_to_odf_pt(line))),
                _ => {
                    let pct = f64::from(line) * 100.0 / 240.0;
                    format_odf_length(pct, "%").map(|s| ("fo:line-height", s))
                }
            };
        }
    }

    fn apply_ind_attrs(&mut self, attrs: &BTreeMap<String, String>) {
        if let Some(tw) = attrs
            .get("left")
            .or_else(|| attrs.get("start"))
            .and_then(|v| v.trim().parse::<i32>().ok())
        {
            self.indent_left_twips = Some(tw);
        }
        if let Some(tw) = attrs
            .get("right")
            .or_else(|| attrs.get("end"))
            .and_then(|v| v.trim().parse::<i32>().ok())
        {
            self.indent_right_twips = Some(tw);
        }
        if let Some(hanging) = attrs
            .get("hanging")
            .and_then(|v| v.trim().parse::<i32>().ok())
        {
            self.text_indent_twips = Some(-hanging.abs());
        } else if let Some(first) = attrs
            .get("firstLine")
            .and_then(|v| v.trim().parse::<i32>().ok())
        {
            self.text_indent_twips = Some(first);
        }
    }

    fn apply_pbdr_elem(&mut self, pbdr: &OoxmlElement, theme: &ThemeCatalog) {
        for edge_el in child_elements(pbdr) {
            if edge_el.namespace != XmlNamespace::Wml {
                continue;
            }
            let idx = match edge_el.local_name.as_ref() {
                "top" => 0,
                "left" | "start" => 1,
                "bottom" => 2,
                "right" | "end" => 3,
                _ => continue,
            };
            let Some(val) = edge_el.wml_attr("val") else {
                continue;
            };
            let sz = parse_wml_u32(edge_el, "sz");
            let col = resolve_wml_color_from_elem(edge_el, "color", theme);
            self.borders[idx] = Some(format_odf_border(val, sz, col.as_deref()));
            if let Some(sp) = parse_wml_u32(edge_el, "space") {
                self.paddings_pt[idx] = Some(sp);
            }
        }
    }

    fn apply_tabs_elem(&mut self, tabs_el: &OoxmlElement) {
        for tab in child_elements(tabs_el) {
            if !tab.is_wml("tab") {
                continue;
            }
            let Some(pos) = parse_wml_i32(tab, "pos") else {
                continue;
            };
            let Some(raw_val) = tab.wml_attr("val") else {
                continue;
            };
            let align = match raw_val {
                "clear" => continue,
                "center" => "center",
                "right" | "end" => "right",
                "decimal" => "char",
                _ => "left",
            };
            let leader = match tab.wml_attr("leader") {
                Some("dot") => Some("dotted"),
                Some("hyphen") => Some("dash"),
                Some("underscore") => Some("solid"),
                Some("none") => Some("none"),
                _ => None,
            };
            self.tab_stops.push(OdfTabStopOut {
                pos_twips: pos,
                align,
                leader,
            });
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.align.is_none()
            && self.line_height_attr.is_none()
            && self.space_before_twips.is_none()
            && self.space_after_twips.is_none()
            && self.indent_left_twips.is_none()
            && self.indent_right_twips.is_none()
            && self.text_indent_twips.is_none()
            && self.borders.iter().all(Option::is_none)
            && self.paddings_pt.iter().all(Option::is_none)
            && self.shading.is_none()
            && self.keep_next.is_none()
            && self.keep_lines.is_none()
            && self.break_before_page.is_none()
            && self.break_after_page.is_none()
            && self.widow_control.is_none()
            && self.bidi.is_none()
            && self.page_number.is_none()
            && self.default_tab_stop_twips.is_none()
            && self.tab_stops.is_empty()
            && self.drop_cap.is_none()
            && self.suppress_line_numbers.is_none()
            && self.suppress_auto_hyphens.is_none()
            && self.hyphenation_ladder_count.is_none()
    }

    pub(super) fn write_xml(
        &self,
        out: &mut String,
        warnings: &mut WarningCollector,
    ) -> Result<(), IoError> {
        if self.is_empty() {
            return Ok(());
        }
        let mut attrs = String::new();
        self.write_layout_attrs(&mut attrs);
        self.write_box_attrs(&mut attrs, warnings)?;
        if attrs.is_empty() && self.tab_stops.is_empty() && self.drop_cap.is_none() {
            return Ok(());
        }
        let _ = write!(out, "<style:paragraph-properties{attrs}");
        if self.tab_stops.is_empty() && self.drop_cap.is_none() {
            out.push_str("/>");
        } else {
            out.push('>');
            if let Some(dc) = &self.drop_cap {
                write_odf_drop_cap_xml(out, dc, warnings)?;
            }
            if !self.tab_stops.is_empty() {
                out.push_str("<style:tab-stops>");
                for tab in &self.tab_stops {
                    let pos = twips_to_odf_pt(tab.pos_twips);
                    let _ = write!(
                        out,
                        r#"<style:tab-stop style:position="{pos}" style:type="{}""#,
                        tab.align
                    );
                    if let Some(leader) = tab.leader {
                        let _ = write!(out, r#" style:leader-style="{leader}""#);
                    }
                    out.push_str("/>");
                }
                out.push_str("</style:tab-stops>");
            }
            out.push_str("</style:paragraph-properties>");
        }
        Ok(())
    }

    fn write_layout_attrs(&self, attrs: &mut String) {
        if let Some(al) = self.align {
            let _ = write!(attrs, r#" fo:text-align="{al}""#);
            if al == "justify" {
                attrs.push_str(r#" fo:text-align-last="start""#);
            }
        }
        if let Some((attr, val)) = &self.line_height_attr {
            let _ = write!(attrs, r#" {attr}="{val}""#);
        }
        if let Some(b) = self.space_before_twips {
            let _ = write!(attrs, r#" fo:margin-top="{}""#, twips_to_odf_pt(b));
        }
        if let Some(a) = self.space_after_twips {
            let _ = write!(attrs, r#" fo:margin-bottom="{}""#, twips_to_odf_pt(a));
        }
        if let Some(l) = self.indent_left_twips {
            let _ = write!(attrs, r#" fo:margin-left="{}""#, twips_to_odf_pt(l));
        }
        if let Some(r) = self.indent_right_twips {
            let _ = write!(attrs, r#" fo:margin-right="{}""#, twips_to_odf_pt(r));
        }
        if let Some(ti) = self.text_indent_twips {
            let _ = write!(attrs, r#" fo:text-indent="{}""#, twips_to_odf_pt(ti));
        }
        self.write_flow_break_attrs(attrs);
    }

    fn write_flow_break_attrs(&self, attrs: &mut String) {
        if let Some(kn) = self.keep_next {
            let _ = write!(
                attrs,
                r#" fo:keep-with-next="{}""#,
                if kn { "always" } else { "auto" }
            );
        }
        if let Some(kl) = self.keep_lines {
            let _ = write!(
                attrs,
                r#" fo:keep-together="{}""#,
                if kl { "always" } else { "auto" }
            );
        }
        if let Some(bb) = self.break_before_page {
            let _ = write!(
                attrs,
                r#" fo:break-before="{}""#,
                if bb { "page" } else { "auto" }
            );
        }
        if let Some(ba) = self.break_after_page {
            let _ = write!(
                attrs,
                r#" fo:break-after="{}""#,
                if ba { "page" } else { "auto" }
            );
        }
        if let Some(wc) = self.widow_control {
            let val = if wc { "2" } else { "0" };
            let _ = write!(attrs, r#" fo:widows="{val}" fo:orphans="{val}""#);
        }
        if let Some(bidi) = self.bidi {
            let _ = write!(
                attrs,
                r#" style:writing-mode="{}""#,
                if bidi { "rl-tb" } else { "lr-tb" }
            );
        }
        if let Some(pn) = self.page_number {
            let _ = write!(attrs, r#" style:page-number="{}""#, pn.max(1));
        }
        if let Some(ts) = self.default_tab_stop_twips {
            let _ = write!(
                attrs,
                r#" style:tab-stop-distance="{}""#,
                twips_to_odf_pt(ts.max(0))
            );
        }
        if let Some(sup) = self.suppress_line_numbers {
            let _ = write!(attrs, r#" text:number-lines="{}""#, !sup);
        }
        if let Some(ladder) = self.hyphenation_ladder_count {
            if ladder == 0 {
                attrs.push_str(r#" fo:hyphenation-ladder-count="no-limit""#);
            } else {
                let _ = write!(attrs, r#" fo:hyphenation-ladder-count="{ladder}""#);
            }
        }
    }

    fn write_box_attrs(
        &self,
        attrs: &mut String,
        warnings: &mut WarningCollector,
    ) -> Result<(), IoError> {
        const EDGE_NAMES: [&str; 4] = ["top", "left", "bottom", "right"];
        for (idx, edge) in EDGE_NAMES.iter().enumerate() {
            if let Some(bdr) = &self.borders[idx] {
                let esc = esc_attr(bdr, warnings)?;
                let _ = write!(attrs, r#" fo:border-{edge}="{esc}""#);
            }
            if let Some(pad) = self.paddings_pt[idx] {
                let _ = write!(attrs, r#" fo:padding-{edge}="{pad}pt""#);
            }
        }
        if let Some(shd) = &self.shading
            && let Some(odf) = ooxml_color_to_odf(shd)
        {
            let _ = write!(attrs, r#" fo:background-color="{odf}""#);
        }
        Ok(())
    }
}

fn write_odf_drop_cap_xml(
    out: &mut String,
    dc: &OdtDropCap,
    warnings: &mut WarningCollector,
) -> Result<(), IoError> {
    let lines = dc
        .lines
        .clamp(DropCapSpec::MIN_LINES, DropCapSpec::MAX_LINES);
    let length = dc
        .char_count
        .clamp(DropCapSpec::MIN_CHARS, DropCapSpec::MAX_CHARS);
    let dist = twips_to_odf_pt(dc.distance_twips.clamp(0, DropCapSpec::MAX_DISTANCE_TWIPS));
    let _ = write!(
        out,
        r#"<style:drop-cap style:lines="{lines}" style:length="{length}" style:distance="{dist}""#
    );
    if let Some(sname) = dc.style_name.as_deref().filter(|s| !s.is_empty()) {
        let esc = esc_attr(sname, warnings)?;
        let _ = write!(out, r#" style:style-name="{esc}""#);
    }
    out.push_str("/>");
    Ok(())
}

/// Resolved style catalog and ODF style emitter state.
pub(super) struct ExportStyleCatalog {
    pub(super) flat_xml: bool,
    pub(super) theme: ThemeCatalog,
    pub(super) style_defs: Vec<StyleDefinition>,
    pub(super) default_tab_stop_twips: Option<i32>,
    pub(super) hyphenation: HyphenationSettings,
    pub(super) para_name_map: BTreeMap<String, String>,
    pub(super) char_name_map: BTreeMap<String, String>,
    pub(super) table_styles: BTreeMap<String, StyleDefinition>,
    pub(super) default_table_style_id: Option<String>,
    pub(super) content_fonts: BTreeSet<String>,
    pub(super) styles_fonts: BTreeSet<String>,
    pub(super) content_auto: AutoStyleScope,
    pub(super) styles_auto: AutoStyleScope,
    pub(super) need_hyperlink_style: bool,
    pub(super) need_footnote_ref_style: bool,
    pub(super) need_endnote_ref_style: bool,
    doc_defaults_para: OdfParaStyleSpec,
    doc_defaults_text: OdfTextStyleSpec,
    style_num_links: BTreeMap<String, (String, Option<u8>)>,
    style_tabs: BTreeMap<String, Vec<OdfTabStopOut>>,
    footnote_pr_xml: Option<String>,
    endnote_pr_xml: Option<String>,
    line_numbering_xml: Option<String>,
}

impl ExportStyleCatalog {
    pub(super) fn from_package(pkg: &OoxmlPackage) -> Self {
        let theme = ThemeCatalog::from_package(pkg);
        let compat = CompatibilityProfile::from_package(pkg);
        let cascade = StyleCascade::from_package(pkg, &theme, &compat);
        let style_defs = list_styles(pkg);

        let extras = parse_styles_xml_extras(pkg, &theme, &cascade);
        let (default_tab_stop_twips, footnote_pr_xml, endnote_pr_xml) = parse_settings_extras(pkg);
        let hyphenation = read_hyphenation_settings(pkg);

        let maps = build_style_maps(&style_defs);

        Self {
            flat_xml: false,
            theme,
            style_defs,
            default_tab_stop_twips,
            hyphenation,
            para_name_map: maps.para_map,
            char_name_map: maps.char_map,
            table_styles: maps.table_styles,
            default_table_style_id: maps.default_table_style_id,
            content_fonts: BTreeSet::new(),
            styles_fonts: BTreeSet::new(),
            content_auto: AutoStyleScope::default(),
            styles_auto: AutoStyleScope::default(),
            need_hyperlink_style: false,
            need_footnote_ref_style: false,
            need_endnote_ref_style: false,
            doc_defaults_para: extras.doc_defaults_para,
            doc_defaults_text: extras.doc_defaults_text,
            style_num_links: extras.style_num_links,
            style_tabs: extras.style_tabs,
            footnote_pr_xml,
            endnote_pr_xml,
            line_numbering_xml: None,
        }
    }

    pub(super) fn set_line_numbering_xml(&mut self, xml: Option<String>) {
        self.line_numbering_xml = xml;
    }

    pub(super) fn auto_scope_mut(
        &mut self,
        scope: ExportStyleScope,
    ) -> (&mut AutoStyleScope, &mut BTreeSet<String>) {
        if self.flat_xml {
            return (&mut self.content_auto, &mut self.content_fonts);
        }
        match scope {
            ExportStyleScope::Content => (&mut self.content_auto, &mut self.content_fonts),
            ExportStyleScope::MasterHeaderFooter => (&mut self.styles_auto, &mut self.styles_fonts),
        }
    }

    pub(super) fn odf_para_style_name(&self, ooxml_id: &str) -> &str {
        self.para_name_map
            .get(ooxml_id)
            .map_or("Standard", String::as_str)
    }

    pub(super) fn odf_char_style_name(&self, ooxml_id: &str) -> Option<&str> {
        self.char_name_map
            .get(ooxml_id)
            .map(String::as_str)
            .filter(|s| !s.is_empty())
    }

    pub(super) fn style_num_link(&self, style_id: &str) -> Option<(&str, u8)> {
        let mut cur = Some(style_id);
        let mut seen = BTreeSet::new();
        while let Some(id) = cur {
            if seen.len() >= MAX_STYLE_CHAIN_DEPTH || !seen.insert(id) {
                break;
            }
            if let Some((num_id, ilvl)) = self.style_num_links.get(id) {
                return Some((num_id.as_str(), ilvl.unwrap_or(0)));
            }
            cur = self
                .style_defs
                .iter()
                .find(|d| d.style_id == id)
                .and_then(|d| d.based_on.as_deref());
        }
        None
    }

    pub(super) fn style_outline_level(&self, style_id: &str) -> Option<u8> {
        let mut cur = Some(style_id);
        let mut seen = BTreeSet::new();
        while let Some(id) = cur {
            if seen.len() >= MAX_STYLE_CHAIN_DEPTH || !seen.insert(id) {
                break;
            }
            let Some(def) = self
                .style_defs
                .iter()
                .find(|d| d.kind == StyleKind::Paragraph && d.style_id == id)
            else {
                break;
            };
            if let Some(raw_lvl) = def
                .p_pr
                .iter()
                .find(|p| p.local_name == "outlineLvl")
                .and_then(|p| p.attributes.get("val"))
                .and_then(|v| v.trim().parse::<u8>().ok())
            {
                return (raw_lvl <= 8).then(|| raw_lvl.saturating_add(1));
            }
            cur = def.based_on.as_deref();
        }
        heading_level_1based(style_id)
    }

    pub(super) fn write_font_face_decls_xml(
        fonts: &BTreeSet<String>,
        out: &mut String,
        warnings: &mut WarningCollector,
    ) -> Result<(), IoError> {
        out.push_str("<office:font-face-decls>");
        for font in fonts {
            let esc_name = esc_attr(font, warnings)?;
            let fam_val = if font.contains(char::is_whitespace) {
                format!("'{font}'")
            } else {
                font.clone()
            };
            let esc_fam = esc_attr(&fam_val, warnings)?;
            let _ = write!(
                out,
                r#"<style:font-face style:name="{esc_name}" svg:font-family="{esc_fam}"/>"#
            );
        }
        out.push_str("</office:font-face-decls>");
        Ok(())
    }

    pub(super) fn write_office_styles_xml(
        &mut self,
        out: &mut String,
        list_styles_xml: &str,
        warnings: &mut WarningCollector,
    ) -> Result<(), IoError> {
        out.push_str("<office:styles>");
        self.write_default_styles_xml(out, warnings)?;

        let mut emitted_para_names = BTreeSet::new();
        let mut emitted_char_names = BTreeSet::new();

        for def in &self.style_defs {
            match def.kind {
                StyleKind::Paragraph => {
                    let Some(odf_name) = self.para_name_map.get(&def.style_id).cloned() else {
                        continue;
                    };
                    if !emitted_para_names.insert(odf_name.clone()) {
                        continue;
                    }
                    let tabs = self
                        .style_tabs
                        .get(&def.style_id)
                        .map_or(&[][..], Vec::as_slice);
                    let mut ctx = NamedStyleCtx {
                        name_map: &self.para_name_map,
                        theme: &self.theme,
                        fonts: &mut self.styles_fonts,
                        warnings,
                    };
                    write_named_para_style(out, def, &odf_name, tabs, &mut ctx)?;
                }
                StyleKind::Character => {
                    let Some(odf_name) = self.char_name_map.get(&def.style_id).cloned() else {
                        continue;
                    };
                    if odf_name.is_empty() || !emitted_char_names.insert(odf_name.clone()) {
                        continue;
                    }
                    let mut ctx = NamedStyleCtx {
                        name_map: &self.char_name_map,
                        theme: &self.theme,
                        fonts: &mut self.styles_fonts,
                        warnings,
                    };
                    write_named_char_style(out, def, &odf_name, &mut ctx)?;
                }
                StyleKind::Table | StyleKind::Numbering => {}
            }
        }

        if !emitted_para_names.contains("Standard") {
            out.push_str(
                r#"<style:style style:name="Standard" style:display-name="Normal" style:family="paragraph"/>"#,
            );
        }
        if self.need_hyperlink_style && !emitted_char_names.contains("Internet_20_link") {
            out.push_str(
                r##"<style:style style:name="Internet_20_link" style:display-name="Internet link" style:family="text"><style:text-properties fo:color="#0563c1" style:text-underline-style="solid" style:text-underline-type="single"/></style:style>"##,
            );
        }
        if self.need_footnote_ref_style && !emitted_char_names.contains("Footnote_20_Symbol") {
            out.push_str(
                r#"<style:style style:name="Footnote_20_Symbol" style:display-name="Footnote Symbol" style:family="text"><style:text-properties style:text-position="super 58%"/></style:style>"#,
            );
        }
        if self.need_endnote_ref_style && !emitted_char_names.contains("Endnote_20_Symbol") {
            out.push_str(
                r#"<style:style style:name="Endnote_20_Symbol" style:display-name="Endnote Symbol" style:family="text"><style:text-properties style:text-position="super 58%"/></style:style>"#,
            );
        }

        out.push_str(list_styles_xml);
        if let Some(fn_cfg) = &self.footnote_pr_xml {
            out.push_str(fn_cfg);
        }
        if let Some(en_cfg) = &self.endnote_pr_xml {
            out.push_str(en_cfg);
        }
        if let Some(ln_cfg) = &self.line_numbering_xml {
            out.push_str(ln_cfg);
        }
        out.push_str("</office:styles>");
        Ok(())
    }

    fn write_default_styles_xml(
        &mut self,
        out: &mut String,
        warnings: &mut WarningCollector,
    ) -> Result<(), IoError> {
        let mut p_spec = self.doc_defaults_para.clone();
        if let Some(ts) = self.default_tab_stop_twips {
            p_spec.default_tab_stop_twips = Some(ts);
        }
        let hs = self.hyphenation;
        let has_custom_hyph = hs.auto_hyphenation
            || hs.consecutive_hyphen_limit > 0
            || hs.min_leading_chars != HyphenationSettings::DEFAULT_EDGE_CHARS
            || hs.min_trailing_chars != HyphenationSettings::DEFAULT_EDGE_CHARS;
        if hs.consecutive_hyphen_limit > 0 {
            p_spec.hyphenation_ladder_count = Some(hs.consecutive_hyphen_limit);
        } else if hs.auto_hyphenation {
            p_spec.hyphenation_ladder_count = Some(0);
        }

        let mut p_xml = String::new();
        p_spec.write_xml(&mut p_xml, warnings)?;

        let mut para_t_spec = self.doc_defaults_text.clone();
        if has_custom_hyph {
            if hs.auto_hyphenation {
                para_t_spec.hyphenate = Some(true);
            }
            if hs.auto_hyphenation
                || hs.min_leading_chars != HyphenationSettings::DEFAULT_EDGE_CHARS
            {
                para_t_spec.hyphenation_remain_chars = Some(hs.min_leading_chars);
            }
            if hs.auto_hyphenation
                || hs.min_trailing_chars != HyphenationSettings::DEFAULT_EDGE_CHARS
            {
                para_t_spec.hyphenation_push_chars = Some(hs.min_trailing_chars);
            }
        }
        let mut para_t_xml = String::new();
        para_t_spec.write_xml(&mut para_t_xml, &mut self.styles_fonts, warnings)?;

        let mut t_xml = String::new();
        self.doc_defaults_text
            .write_xml(&mut t_xml, &mut self.styles_fonts, warnings)?;

        let _ = write!(
            out,
            r#"<style:default-style style:family="paragraph">{p_xml}{para_t_xml}</style:default-style>"#
        );
        if !t_xml.is_empty() {
            let _ = write!(
                out,
                r#"<style:default-style style:family="text">{t_xml}</style:default-style>"#
            );
        }
        if let Some(def_tbl_id) = &self.default_table_style_id
            && let Some(def_tbl) = self.table_styles.get(def_tbl_id)
        {
            let mut tbl_attrs = String::new();
            for prop in &def_tbl.tbl_pr {
                match prop.local_name.as_str() {
                    "jc" => {
                        if let Some(val) = prop.attributes.get("val").map(String::as_str) {
                            let odf_align = match val {
                                "center" => Some("center"),
                                "right" | "end" => Some("right"),
                                "left" | "start" => Some("left"),
                                _ => None,
                            };
                            if let Some(a) = odf_align {
                                let _ = write!(tbl_attrs, r#" table:align="{a}""#);
                            }
                        }
                    }
                    "tblInd" => {
                        if prop.attributes.get("type").map_or("dxa", String::as_str) == "dxa"
                            && let Some(w) = prop
                                .attributes
                                .get("w")
                                .and_then(|s| s.trim().parse::<i32>().ok())
                        {
                            let _ =
                                write!(tbl_attrs, r#" fo:margin-left="{}""#, twips_to_odf_pt(w));
                        }
                    }
                    _ => {}
                }
            }
            if !tbl_attrs.is_empty() {
                let _ = write!(
                    out,
                    r#"<style:default-style style:family="table"><style:table-properties{tbl_attrs}/></style:default-style>"#
                );
            }
        }
        out.push_str(r#"<style:default-style style:family="graphic"/>"#);
        Ok(())
    }
}

struct NamedStyleCtx<'a> {
    name_map: &'a BTreeMap<String, String>,
    theme: &'a ThemeCatalog,
    fonts: &'a mut BTreeSet<String>,
    warnings: &'a mut WarningCollector,
}

fn write_named_para_style(
    out: &mut String,
    def: &StyleDefinition,
    odf_name: &str,
    tabs: &[OdfTabStopOut],
    ctx: &mut NamedStyleCtx<'_>,
) -> Result<(), IoError> {
    let esc_name = esc_attr(odf_name, ctx.warnings)?;
    let display = if def.name.is_empty() {
        odf_name
    } else {
        def.name.as_str()
    };
    let esc_disp = esc_attr(display, ctx.warnings)?;
    let _ = write!(
        out,
        r#"<style:style style:name="{esc_name}" style:display-name="{esc_disp}" style:family="paragraph""#
    );
    if let Some(based_on) = &def.based_on
        && let Some(parent_odf) = ctx.name_map.get(based_on)
        && parent_odf != odf_name
    {
        let esc_parent = esc_attr(parent_odf, ctx.warnings)?;
        let _ = write!(out, r#" style:parent-style-name="{esc_parent}""#);
    }
    if let Some(next_id) = &def.next
        && let Some(next_odf) = ctx.name_map.get(next_id)
    {
        let esc_next = esc_attr(next_odf, ctx.warnings)?;
        let _ = write!(out, r#" style:next-style-name="{esc_next}""#);
    }
    let p_spec = OdfParaStyleSpec::from_props(&def.p_pr, &def.p_borders, tabs, ctx.theme);
    if let Some(lvl) = p_spec
        .outline_lvl
        .map(|l| l.saturating_add(1))
        .or_else(|| heading_level_1based(&def.style_id))
    {
        let _ = write!(out, r#" style:default-outline-level="{lvl}""#);
    }

    let mut t_spec = OdfTextStyleSpec::from_props(&def.r_pr, ctx.theme);
    if t_spec.hyphenate.is_none()
        && let Some(sup) = p_spec.suppress_auto_hyphens
    {
        t_spec.hyphenate = Some(!sup);
    }

    let mut inner = String::new();
    p_spec.write_xml(&mut inner, ctx.warnings)?;
    t_spec.write_xml(&mut inner, ctx.fonts, ctx.warnings)?;
    if inner.is_empty() {
        out.push_str("/>");
    } else {
        let _ = write!(out, ">{inner}</style:style>");
    }
    Ok(())
}

fn write_named_char_style(
    out: &mut String,
    def: &StyleDefinition,
    odf_name: &str,
    ctx: &mut NamedStyleCtx<'_>,
) -> Result<(), IoError> {
    let esc_name = esc_attr(odf_name, ctx.warnings)?;
    let display = if def.name.is_empty() {
        odf_name
    } else {
        def.name.as_str()
    };
    let esc_disp = esc_attr(display, ctx.warnings)?;
    let _ = write!(
        out,
        r#"<style:style style:name="{esc_name}" style:display-name="{esc_disp}" style:family="text""#
    );
    if let Some(based_on) = &def.based_on
        && let Some(parent_odf) = ctx.name_map.get(based_on).filter(|s| !s.is_empty())
        && parent_odf != odf_name
    {
        let esc_parent = esc_attr(parent_odf, ctx.warnings)?;
        let _ = write!(out, r#" style:parent-style-name="{esc_parent}""#);
    }
    let t_spec = OdfTextStyleSpec::from_props(&def.r_pr, ctx.theme);
    let mut inner = String::new();
    t_spec.write_xml(&mut inner, ctx.fonts, ctx.warnings)?;
    if inner.is_empty() {
        out.push_str("/>");
    } else {
        let _ = write!(out, ">{inner}</style:style>");
    }
    Ok(())
}

struct StyleNameMaps {
    para_map: BTreeMap<String, String>,
    char_map: BTreeMap<String, String>,
    table_styles: BTreeMap<String, StyleDefinition>,
    default_table_style_id: Option<String>,
}

fn build_style_maps(defs: &[StyleDefinition]) -> StyleNameMaps {
    let mut para_map = BTreeMap::new();
    let mut char_map = BTreeMap::new();
    let mut table_styles = BTreeMap::new();
    let mut default_table_style_id = None;

    let mut used_para = BTreeSet::new();
    let mut used_char = BTreeSet::new();

    for def in defs {
        match def.kind {
            StyleKind::Paragraph => {
                if let Some(wk) = well_known_para_odf_name(&def.style_id)
                    && used_para.insert(wk.to_owned())
                {
                    para_map.insert(def.style_id.clone(), wk.to_owned());
                }
            }
            StyleKind::Character => {
                if def.style_id == "DefaultParagraphFont" {
                    char_map.insert(def.style_id.clone(), String::new());
                } else if let Some(wk) = well_known_char_odf_name(&def.style_id)
                    && used_char.insert(wk.to_owned())
                {
                    char_map.insert(def.style_id.clone(), wk.to_owned());
                }
            }
            StyleKind::Table => {
                if def.is_default {
                    default_table_style_id = Some(def.style_id.clone());
                }
                table_styles.insert(def.style_id.clone(), def.clone());
            }
            StyleKind::Numbering => {}
        }
    }

    for def in defs {
        match def.kind {
            StyleKind::Paragraph if !para_map.contains_key(&def.style_id) => {
                let base = sanitize_odf_ncname(&def.style_id, "S");
                let unique = deduplicate_name(&base, &mut used_para);
                para_map.insert(def.style_id.clone(), unique);
            }
            StyleKind::Character if !char_map.contains_key(&def.style_id) => {
                let base = sanitize_odf_ncname(&def.style_id, "C");
                let unique = deduplicate_name(&base, &mut used_char);
                char_map.insert(def.style_id.clone(), unique);
            }
            _ => {}
        }
    }

    StyleNameMaps {
        para_map,
        char_map,
        table_styles,
        default_table_style_id,
    }
}

fn well_known_para_odf_name(style_id: &str) -> Option<&'static str> {
    match style_id {
        "Normal" => Some("Standard"),
        "BodyText" => Some("Text_20_body"),
        "Heading1" => Some("Heading_20_1"),
        "Heading2" => Some("Heading_20_2"),
        "Heading3" => Some("Heading_20_3"),
        "Heading4" => Some("Heading_20_4"),
        "Heading5" => Some("Heading_20_5"),
        "Heading6" => Some("Heading_20_6"),
        "Heading7" => Some("Heading_20_7"),
        "Heading8" => Some("Heading_20_8"),
        "Heading9" => Some("Heading_20_9"),
        "Title" => Some("Title"),
        "Subtitle" => Some("Subtitle"),
        "Quote" => Some("Quotations"),
        "CodeBlock" => Some("Preformatted_20_Text"),
        "FootnoteText" => Some("Footnote"),
        "EndnoteText" => Some("Endnote"),
        "Header" => Some("Header"),
        "Footer" => Some("Footer"),
        _ => None,
    }
}

fn well_known_char_odf_name(style_id: &str) -> Option<&'static str> {
    match style_id {
        "Hyperlink" => Some("Internet_20_link"),
        "FootnoteReference" => Some("Footnote_20_Symbol"),
        "EndnoteReference" => Some("Endnote_20_Symbol"),
        _ => None,
    }
}

fn heading_level_1based(style_id: &str) -> Option<u8> {
    let lvl = style_id.strip_prefix("Heading")?.parse::<u8>().ok()?;
    (1..=9).contains(&lvl).then_some(lvl)
}

fn deduplicate_name(base: &str, used: &mut BTreeSet<String>) -> String {
    if used.insert(base.to_owned()) {
        return base.to_owned();
    }
    for n in 2u32..100_000 {
        let cand = format!("{base}_{n}");
        if used.insert(cand.clone()) {
            return cand;
        }
    }
    format!("{base}_x")
}

struct StylesXmlExtras {
    doc_defaults_para: OdfParaStyleSpec,
    doc_defaults_text: OdfTextStyleSpec,
    style_num_links: BTreeMap<String, (String, Option<u8>)>,
    style_tabs: BTreeMap<String, Vec<OdfTabStopOut>>,
}

fn parse_styles_xml_extras(
    pkg: &OoxmlPackage,
    theme: &ThemeCatalog,
    cascade: &StyleCascade,
) -> StylesXmlExtras {
    let mut def_p = OdfParaStyleSpec::default();
    let mut def_t = OdfTextStyleSpec::default();
    let mut num_links = BTreeMap::new();
    let mut tabs_map = BTreeMap::new();

    let cascade_default = cascade.doc_defaults_run_style();
    if let Some(fam) = cascade_default.font_family.as_deref() {
        def_t.font_latin = Some(fam.to_owned());
    }
    if let Some(ea) = cascade_default.font_family_east_asia.as_deref() {
        def_t.font_ea = Some(ea.to_owned());
    }
    if let Some(cs) = cascade_default.font_family_cs() {
        def_t.font_cs = Some(cs.to_owned());
    }

    let Some(styles_root) = styles_part_id(pkg)
        .and_then(|id| pkg.part(&id))
        .map(|p| &p.root)
    else {
        return StylesXmlExtras {
            doc_defaults_para: def_p,
            doc_defaults_text: def_t,
            style_num_links: num_links,
            style_tabs: tabs_map,
        };
    };

    if let Some(dd) = find_wml_child(styles_root, "docDefaults") {
        if let Some(ppr) = find_wml_child(dd, "pPrDefault").and_then(|d| find_wml_child(d, "pPr")) {
            def_p = OdfParaStyleSpec::from_ppr_elem(ppr, theme, false);
        }
        if let Some(rpr) = find_wml_child(dd, "rPrDefault").and_then(|d| find_wml_child(d, "rPr")) {
            let parsed_t = OdfTextStyleSpec::from_rpr_elem(rpr, theme);
            def_t.merge_from(&parsed_t);
        }
    }

    for st in child_elements(styles_root) {
        if !st.is_wml("style") {
            continue;
        }
        let Some(id) = st.wml_attr("styleId") else {
            continue;
        };
        if let Some(ppr) = find_wml_child(st, "pPr") {
            let parsed = OdfParaStyleSpec::from_ppr_elem(ppr, theme, true);
            if let Some(num_id) = parsed.num_id {
                num_links.insert(id.to_owned(), (num_id, parsed.ilvl));
            }
            if !parsed.tab_stops.is_empty() {
                tabs_map.insert(id.to_owned(), parsed.tab_stops);
            }
        }
    }

    StylesXmlExtras {
        doc_defaults_para: def_p,
        doc_defaults_text: def_t,
        style_num_links: num_links,
        style_tabs: tabs_map,
    }
}

fn parse_settings_extras(pkg: &OoxmlPackage) -> (Option<i32>, Option<String>, Option<String>) {
    let Some(settings_root) = settings_part_id(pkg)
        .and_then(|id| pkg.part(&id))
        .map(|p| &p.root)
    else {
        return (None, None, None);
    };
    let default_tab = find_wml_child(settings_root, "defaultTabStop")
        .and_then(|e| parse_wml_i32(e, "val"))
        .filter(|&v| v > 0);
    let fn_cfg =
        find_wml_child(settings_root, "footnotePr").and_then(|e| build_note_cfg_xml(e, "footnote"));
    let en_cfg =
        find_wml_child(settings_root, "endnotePr").and_then(|e| build_note_cfg_xml(e, "endnote"));
    (default_tab, fn_cfg, en_cfg)
}

fn build_note_cfg_xml(elem: &OoxmlElement, note_class: &str) -> Option<String> {
    let mut attrs = format!(r#" text:note-class="{note_class}""#);
    let mut has_any = false;
    if let Some(fmt) = find_wml_child(elem, "numFmt")
        .and_then(|e| e.wml_attr("val"))
        .and_then(ooxml_num_format_to_odf)
        .filter(|s| !s.is_empty())
    {
        let _ = write!(attrs, r#" style:num-format="{fmt}""#);
        has_any = true;
    }
    if let Some(start) = find_wml_child(elem, "numStart")
        .and_then(|e| parse_wml_u32(e, "val"))
        .filter(|&v| v >= 1)
    {
        let _ = write!(attrs, r#" text:start-value="{start}""#);
        has_any = true;
    }
    if let Some(pos) = find_wml_child(elem, "pos").and_then(|e| e.wml_attr("val")) {
        let mapped = match pos {
            "pageBottom" => Some("page"),
            "beneathText" => Some("text"),
            "docEnd" => Some("document"),
            _ => None,
        };
        if let Some(m) = mapped {
            let _ = write!(attrs, r#" text:footnotes-position="{m}""#);
            has_any = true;
        }
    }
    if let Some(rst) = find_wml_child(elem, "numRestart").and_then(|e| e.wml_attr("val")) {
        let mapped = match rst {
            "continuous" => Some("document"),
            "eachSect" => Some("chapter"),
            "eachPage" => Some("page"),
            _ => None,
        };
        if let Some(m) = mapped {
            let _ = write!(attrs, r#" text:start-numbering-at="{m}""#);
            has_any = true;
        }
    }
    has_any.then(|| format!("<text:notes-configuration{attrs}/>"))
}

pub(super) fn wml_attr_map(elem: &OoxmlElement) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for attr in &elem.attributes {
        if attr.namespace == XmlNamespace::Wml || attr.namespace == XmlNamespace::None {
            map.insert(
                attr.local_name.as_ref().to_owned(),
                attr.value.as_ref().to_owned(),
            );
        }
    }
    map
}

fn attr_on_off(attrs: &BTreeMap<String, String>) -> bool {
    attrs.get("val").is_none_or(|v| str_on_off(v))
}

pub(super) fn resolve_font_slot<'a>(
    theme_tok: Option<&'a str>,
    explicit: Option<&'a str>,
    theme: &'a ThemeCatalog,
) -> Option<&'a str> {
    if let Some(tok) = theme_tok
        && let Some(resolved) = theme.resolve_font(tok)
    {
        return Some(resolved);
    }
    if let Some(exp) = explicit {
        return Some(theme.resolve_font(exp).unwrap_or(exp));
    }
    None
}

pub(super) fn resolve_wml_color_from_map(
    attrs: &BTreeMap<String, String>,
    theme: &ThemeCatalog,
) -> Option<String> {
    if let Some(slot) = attrs.get("themeColor")
        && let Some(rgb) = theme.resolve_color_with_modifiers(
            slot,
            attrs.get("themeTint").map(String::as_str),
            attrs.get("themeShade").map(String::as_str),
        )
    {
        return Some(rgb.to_hex());
    }
    attrs.get("val").cloned()
}

pub(super) fn resolve_wml_color_attr_key(
    attrs: &BTreeMap<String, String>,
    key: &str,
    theme: &ThemeCatalog,
) -> Option<String> {
    if let Some(slot) = attrs.get("themeColor")
        && let Some(rgb) = theme.resolve_color_with_modifiers(
            slot,
            attrs.get("themeTint").map(String::as_str),
            attrs.get("themeShade").map(String::as_str),
        )
    {
        return Some(rgb.to_hex());
    }
    attrs.get(key).cloned()
}

pub(super) fn resolve_wml_color_from_elem(
    elem: &OoxmlElement,
    key: &str,
    theme: &ThemeCatalog,
) -> Option<String> {
    if let Some(slot) = elem.wml_attr("themeColor")
        && let Some(rgb) = theme.resolve_color_with_modifiers(
            slot,
            elem.wml_attr("themeTint"),
            elem.wml_attr("themeShade"),
        )
    {
        return Some(rgb.to_hex());
    }
    elem.wml_attr(key).map(str::to_owned)
}

pub(super) fn resolve_shading_from_map(
    attrs: &BTreeMap<String, String>,
    theme: &ThemeCatalog,
) -> Option<String> {
    if attrs.get("val").map(String::as_str) == Some("nil") {
        return Some("auto".to_owned());
    }
    if let Some(slot) = attrs.get("themeFill")
        && let Some(rgb) = theme.resolve_color_with_modifiers(
            slot,
            attrs.get("themeFillTint").map(String::as_str),
            attrs.get("themeFillShade").map(String::as_str),
        )
    {
        return Some(rgb.to_hex());
    }
    attrs.get("fill").cloned()
}

/// Emits XML namespace attributes used on ODF `styles.xml` and `content.xml` roots.
pub(super) fn odf_common_xmlns_attrs() -> String {
    format!(
        r#"xmlns:office="{ODF_OFFICE_NS}" xmlns:style="{ODF_STYLE_NS}" xmlns:text="{ODF_TEXT_NS}" xmlns:table="{ODF_TABLE_NS}" xmlns:draw="{ODF_DRAW_NS}" xmlns:fo="{ODF_FO_NS}" xmlns:xlink="{ODF_XLINK_NS}" xmlns:dc="{ODF_DC_NS}" xmlns:meta="{ODF_META_NS}" xmlns:number="{ODF_NUMBER_NS}" xmlns:svg="{ODF_SVG_NS}" xmlns:loext="{ODF_LOEXT_NS}""#
    )
}

pub(super) fn warn_loss(
    warnings: &mut WarningCollector,
    part: Option<&str>,
    msg: impl Into<String>,
) {
    warnings.push(ImportWarning {
        kind: ImportWarningKind::Loss,
        part: part.map(str::to_owned),
        message: msg.into(),
    });
}
