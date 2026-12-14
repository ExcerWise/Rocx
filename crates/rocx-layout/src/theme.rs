//! DrawingML theme catalog (`a:clrScheme`, `a:fontScheme`), WML `clrSchemeMapping`,
//! and HSL luminance `themeTint` / `themeShade` transforms.

use std::collections::BTreeMap;

use rocx_contracts::PartId;
use rocx_store::{
    OoxmlElement, OoxmlNode, OoxmlPackage, REL_TYPE_THEME, TargetMode, XmlNamespace,
    settings_part_id,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::limits::MAX_THEME_SEARCH_NODES;
use crate::theme_fmt::{ThemeFormatScheme, parse_color_entry, parse_format_scheme};

const MAX_THEME_FONT_NAME_LEN: usize = 64;

/// 24-bit sRGB color resolved from hex literals or theme scheme transforms.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub struct RgbColor {
    /// Red channel (`0..=255`).
    pub r: u8,
    /// Green channel (`0..=255`).
    pub g: u8,
    /// Blue channel (`0..=255`).
    pub b: u8,
}

impl RgbColor {
    /// Constructs an `RgbColor` from channel bytes.
    #[must_use]
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Parses a strict 6-digit hex color string (`"RRGGBB"`), rejecting `#` or `auto`.
    #[must_use]
    pub fn from_hex(raw: &str) -> Option<Self> {
        let bytes = raw.as_bytes();
        if bytes.len() != 6 || !bytes.iter().all(u8::is_ascii_hexdigit) {
            return None;
        }
        let r = u8::from_str_radix(&raw[0..2], 16).ok()?;
        let g = u8::from_str_radix(&raw[2..4], 16).ok()?;
        let b = u8::from_str_radix(&raw[4..6], 16).ok()?;
        Some(Self { r, g, b })
    }

    /// Formats this color as uppercase 6-digit hex without `#`.
    #[must_use]
    pub fn to_hex(self) -> String {
        format!("{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }
}

/// The 12 base slots of a DrawingML `a:clrScheme`.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ThemeColorSlot {
    Dk1 = 0,
    Lt1 = 1,
    Dk2 = 2,
    Lt2 = 3,
    Accent1 = 4,
    Accent2 = 5,
    Accent3 = 6,
    Accent4 = 7,
    Accent5 = 8,
    Accent6 = 9,
    Hlink = 10,
    FolHlink = 11,
}

impl ThemeColorSlot {
    /// Parses a `a:clrScheme` child local name into a [`ThemeColorSlot`].
    #[must_use]
    pub fn from_scheme_name(name: &str) -> Option<Self> {
        match name {
            "dk1" => Some(Self::Dk1),
            "lt1" => Some(Self::Lt1),
            "dk2" => Some(Self::Dk2),
            "lt2" => Some(Self::Lt2),
            "accent1" => Some(Self::Accent1),
            "accent2" => Some(Self::Accent2),
            "accent3" => Some(Self::Accent3),
            "accent4" => Some(Self::Accent4),
            "accent5" => Some(Self::Accent5),
            "accent6" => Some(Self::Accent6),
            "hlink" => Some(Self::Hlink),
            "folHlink" => Some(Self::FolHlink),
            _ => None,
        }
    }

    /// Parses a `w:clrSchemeMapping` attribute value (`dark1`, `light1`, `hyperlink`, etc.).
    #[must_use]
    pub fn from_mapping_value(raw: &str) -> Option<Self> {
        match raw {
            "dark1" | "dk1" => Some(Self::Dk1),
            "light1" | "lt1" => Some(Self::Lt1),
            "dark2" | "dk2" => Some(Self::Dk2),
            "light2" | "lt2" => Some(Self::Lt2),
            "accent1" => Some(Self::Accent1),
            "accent2" => Some(Self::Accent2),
            "accent3" => Some(Self::Accent3),
            "accent4" => Some(Self::Accent4),
            "accent5" => Some(Self::Accent5),
            "accent6" => Some(Self::Accent6),
            "hyperlink" | "hlink" => Some(Self::Hlink),
            "followedHyperlink" | "folHlink" => Some(Self::FolHlink),
            _ => None,
        }
    }
}

/// Resolved theme typefaces from `a:fontScheme` and `w:themeFontLang`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ThemeFonts {
    /// Major (heading) Latin typeface (`a:majorFont/a:latin`).
    pub major_latin: Option<String>,
    /// Minor (body) Latin typeface (`a:minorFont/a:latin`).
    pub minor_latin: Option<String>,
    /// Major East Asian typeface (`a:majorFont/a:ea` or `themeFontLang` supplemental).
    pub major_east_asia: Option<String>,
    /// Minor East Asian typeface (`a:minorFont/a:ea` or `themeFontLang` supplemental).
    pub minor_east_asia: Option<String>,
    /// Major complex-script typeface (`a:majorFont/a:cs`).
    pub major_cs: Option<String>,
    /// Minor complex-script typeface (`a:minorFont/a:cs`).
    pub minor_cs: Option<String>,
    /// Script-keyed supplemental major typefaces (`ISO 15924` script -> typeface).
    pub major_supplemental: BTreeMap<String, String>,
    /// Script-keyed supplemental minor typefaces (`ISO 15924` script -> typeface).
    pub minor_supplemental: BTreeMap<String, String>,
}

/// Document theme colors and font scheme resolved from `word/theme/theme1.xml` and `word/settings.xml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeCatalog {
    colors: BTreeMap<ThemeColorSlot, RgbColor>,
    mapping: BTreeMap<String, ThemeColorSlot>,
    fonts: ThemeFonts,
    #[serde(default)]
    fmt_scheme: ThemeFormatScheme,
}

impl Default for ThemeCatalog {
    fn default() -> Self {
        Self {
            colors: BTreeMap::new(),
            mapping: default_color_mapping(),
            fonts: ThemeFonts::default(),
            fmt_scheme: ThemeFormatScheme::default(),
        }
    }
}

impl ThemeCatalog {
    /// Loads the theme catalog from `pkg` (`REL_TYPE_THEME` or `word/theme/theme1.xml`) and
    /// `word/settings.xml` (`w:clrSchemeMapping`, `w:themeFontLang`).
    #[must_use]
    pub fn from_package(pkg: &OoxmlPackage) -> Self {
        let theme_root = find_theme_part(pkg).map(|p| p.root.as_ref());
        let settings_root = settings_part_id(pkg)
            .and_then(|id| pkg.part(&id))
            .map(|p| p.root.as_ref());
        Self::from_roots(theme_root, settings_root)
    }

    /// Parses a [`ThemeCatalog`] from optional theme and settings root elements.
    #[must_use]
    pub fn from_roots(
        theme_root: Option<&OoxmlElement>,
        settings_root: Option<&OoxmlElement>,
    ) -> Self {
        let colors = theme_root.map(parse_color_scheme).unwrap_or_default();
        let mapping = parse_color_mapping(settings_root);
        let raw_fonts = theme_root.map(parse_font_scheme).unwrap_or_default();
        let fonts = apply_theme_font_lang(raw_fonts, settings_root);
        let fmt_scheme = theme_root.map(parse_format_scheme).unwrap_or_default();
        Self {
            colors,
            mapping,
            fonts,
            fmt_scheme,
        }
    }

    /// Resolves a theme color token (such as `"accent1"`, `"tx1"`, `"dark1"`, `"hyperlink"`)
    /// to its base [`RgbColor`].
    #[must_use]
    pub fn resolve_color(&self, token: &str) -> Option<RgbColor> {
        let mapped = self
            .mapping
            .get(token)
            .copied()
            .or_else(|| normalize_color_token(token, &self.mapping))?;
        self.colors.get(&mapped).copied()
    }

    /// Resolves a theme color token and applies `w:themeTint` / `w:themeShade` HSL luminance transform.
    #[must_use]
    pub fn resolve_color_with_modifiers(
        &self,
        token: &str,
        tint_hex: Option<&str>,
        shade_hex: Option<&str>,
    ) -> Option<RgbColor> {
        self.resolve_color(token)
            .map(|base| apply_theme_tint_shade(base, tint_hex, shade_hex))
    }

    /// Resolves a WML `ST_Theme` token (`"majorAscii"`, `"minorHAnsi"`, etc.) or DrawingML
    /// shorthand (`"+mj-lt"`, `"+mn-lt"`, `"+mj-ea"`, `"+mn-ea"`, `"+mj-cs"`, `"+mn-cs"`).
    #[must_use]
    pub fn resolve_font(&self, token: &str) -> Option<&str> {
        match token {
            "+mj-lt" | "majorAscii" | "majorHAnsi" => self.fonts.major_latin.as_deref(),
            "+mn-lt" | "minorAscii" | "minorHAnsi" => self.fonts.minor_latin.as_deref(),
            "+mj-ea" | "majorEastAsia" => self.fonts.major_east_asia.as_deref(),
            "+mn-ea" | "minorEastAsia" => self.fonts.minor_east_asia.as_deref(),
            "+mj-cs" | "majorBidi" => self.fonts.major_cs.as_deref(),
            "+mn-cs" | "minorBidi" => self.fonts.minor_cs.as_deref(),
            _ => None,
        }
    }

    /// Returns the parsed theme font scheme.
    #[must_use]
    pub const fn fonts(&self) -> &ThemeFonts {
        &self.fonts
    }

    /// Returns the parsed DrawingML `<a:fmtScheme>` style lists.
    #[must_use]
    pub(crate) const fn fmt_scheme(&self) -> &ThemeFormatScheme {
        &self.fmt_scheme
    }

    /// Feeds the theme catalog deterministically into a SHA-256 cascade cache key.
    pub(crate) fn update_hash(&self, hasher: &mut Sha256) {
        hasher.update((self.colors.len() as u64).to_le_bytes());
        for (slot, rgb) in &self.colors {
            hasher.update([*slot as u8, rgb.r, rgb.g, rgb.b]);
        }
        hasher.update((self.mapping.len() as u64).to_le_bytes());
        for (key, slot) in &self.mapping {
            hash_str(hasher, key);
            hasher.update([*slot as u8]);
        }
        hash_opt_str(hasher, self.fonts.major_latin.as_deref());
        hash_opt_str(hasher, self.fonts.minor_latin.as_deref());
        hash_opt_str(hasher, self.fonts.major_east_asia.as_deref());
        hash_opt_str(hasher, self.fonts.minor_east_asia.as_deref());
        hash_opt_str(hasher, self.fonts.major_cs.as_deref());
        hash_opt_str(hasher, self.fonts.minor_cs.as_deref());
        self.fmt_scheme.update_hash(hasher);
    }
}

/// Applies OOXML `w:themeTint` or `w:themeShade` via HSL luminance transformation
/// (ECMA-376 Part 1 §17.3.2.6 / §20.1.2.3).
///
/// When both `tint_hex` and `shade_hex` are validly supplied, `tint_hex` takes precedence
/// and `shade_hex` is ignored per ECMA-376 §17.3.2.6.
#[must_use]
pub fn apply_theme_tint_shade(
    base_rgb: RgbColor,
    tint_hex: Option<&str>,
    shade_hex: Option<&str>,
) -> RgbColor {
    let tint_byte = tint_hex.and_then(parse_hex_byte);
    let shade_byte = shade_hex.and_then(parse_hex_byte);
    if tint_byte.is_none() && shade_byte.is_none() {
        return base_rgb;
    }

    let (h, s, l) = rgb_to_hsl(base_rgb);
    let adjusted_l = if let Some(tint) = tint_byte {
        let factor = f64::from(tint) / 255.0;
        (l * factor + (1.0 - factor)).clamp(0.0, 1.0)
    } else if let Some(shade) = shade_byte {
        let factor = f64::from(shade) / 255.0;
        (l * factor).clamp(0.0, 1.0)
    } else {
        l
    };

    hsl_to_rgb(h, s, adjusted_l)
}

fn find_theme_part(pkg: &OoxmlPackage) -> Option<&rocx_store::OoxmlPart> {
    let main_id = pkg.main_part_id();
    for rel in pkg.relationships().for_owner(Some(main_id)) {
        if rel.rel_type == REL_TYPE_THEME
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && let Some(part) = pkg.part(target)
        {
            return Some(part);
        }
    }
    let fallback = PartId::new("word/theme/theme1.xml").ok()?;
    pkg.part(&fallback)
}

fn default_color_mapping() -> BTreeMap<String, ThemeColorSlot> {
    let mut map = BTreeMap::new();
    for (token, slot) in [
        ("bg1", ThemeColorSlot::Lt1),
        ("background1", ThemeColorSlot::Lt1),
        ("tx1", ThemeColorSlot::Dk1),
        ("text1", ThemeColorSlot::Dk1),
        ("bg2", ThemeColorSlot::Lt2),
        ("background2", ThemeColorSlot::Lt2),
        ("tx2", ThemeColorSlot::Dk2),
        ("text2", ThemeColorSlot::Dk2),
        ("dk1", ThemeColorSlot::Dk1),
        ("dark1", ThemeColorSlot::Dk1),
        ("lt1", ThemeColorSlot::Lt1),
        ("light1", ThemeColorSlot::Lt1),
        ("dk2", ThemeColorSlot::Dk2),
        ("dark2", ThemeColorSlot::Dk2),
        ("lt2", ThemeColorSlot::Lt2),
        ("light2", ThemeColorSlot::Lt2),
        ("accent1", ThemeColorSlot::Accent1),
        ("accent2", ThemeColorSlot::Accent2),
        ("accent3", ThemeColorSlot::Accent3),
        ("accent4", ThemeColorSlot::Accent4),
        ("accent5", ThemeColorSlot::Accent5),
        ("accent6", ThemeColorSlot::Accent6),
        ("hlink", ThemeColorSlot::Hlink),
        ("hyperlink", ThemeColorSlot::Hlink),
        ("folHlink", ThemeColorSlot::FolHlink),
        ("followedHyperlink", ThemeColorSlot::FolHlink),
    ] {
        map.insert(token.to_owned(), slot);
    }
    map
}

fn normalize_color_token(
    token: &str,
    mapping: &BTreeMap<String, ThemeColorSlot>,
) -> Option<ThemeColorSlot> {
    let mapped_key = match token {
        "dark1" => "dk1",
        "light1" => "lt1",
        "dark2" => "dk2",
        "light2" => "lt2",
        "background1" => "bg1",
        "text1" => "tx1",
        "background2" => "bg2",
        "text2" => "tx2",
        "hyperlink" => "hlink",
        "followedHyperlink" => "folHlink",
        _ => token,
    };
    mapping
        .get(mapped_key)
        .copied()
        .or_else(|| ThemeColorSlot::from_mapping_value(mapped_key))
}

fn parse_color_mapping(settings_root: Option<&OoxmlElement>) -> BTreeMap<String, ThemeColorSlot> {
    let mut mapping = default_color_mapping();
    let Some(settings) = settings_root else {
        return mapping;
    };
    let Some(node) = find_first_descendant(settings, &XmlNamespace::Wml, "clrSchemeMapping") else {
        return mapping;
    };
    for attr in &node.attributes {
        if attr.namespace != XmlNamespace::Wml {
            continue;
        }
        let Some(slot) = ThemeColorSlot::from_mapping_value(attr.value.as_ref()) else {
            continue;
        };
        match attr.local_name.as_ref() {
            "bg1" => {
                mapping.insert("bg1".to_owned(), slot);
                mapping.insert("background1".to_owned(), slot);
            }
            "t1" => {
                mapping.insert("tx1".to_owned(), slot);
                mapping.insert("text1".to_owned(), slot);
            }
            "bg2" => {
                mapping.insert("bg2".to_owned(), slot);
                mapping.insert("background2".to_owned(), slot);
            }
            "t2" => {
                mapping.insert("tx2".to_owned(), slot);
                mapping.insert("text2".to_owned(), slot);
            }
            "accent1" | "accent2" | "accent3" | "accent4" | "accent5" | "accent6" => {
                mapping.insert(attr.local_name.as_ref().to_owned(), slot);
            }
            "hyperlink" => {
                mapping.insert("hlink".to_owned(), slot);
                mapping.insert("hyperlink".to_owned(), slot);
            }
            "followedHyperlink" => {
                mapping.insert("folHlink".to_owned(), slot);
                mapping.insert("followedHyperlink".to_owned(), slot);
            }
            _ => {}
        }
    }
    mapping
}

fn parse_color_scheme(theme_root: &OoxmlElement) -> BTreeMap<ThemeColorSlot, RgbColor> {
    let mut colors = BTreeMap::new();
    let Some(scheme) = find_first_descendant(theme_root, &XmlNamespace::DrawingMl, "clrScheme")
    else {
        return colors;
    };
    for child in &scheme.children {
        let Some(slot_elem) = child.as_element() else {
            continue;
        };
        if slot_elem.namespace != XmlNamespace::DrawingMl {
            continue;
        }
        let Some(slot) = ThemeColorSlot::from_scheme_name(slot_elem.local_name.as_ref()) else {
            continue;
        };
        if let Some(rgb) = extract_slot_rgb(slot_elem) {
            colors.insert(slot, rgb);
        }
    }
    colors
}

fn extract_slot_rgb(slot_elem: &OoxmlElement) -> Option<RgbColor> {
    let color_elem = slot_elem.children.iter().find_map(OoxmlNode::as_element)?;
    if color_elem.namespace != XmlNamespace::DrawingMl {
        return None;
    }
    parse_color_entry(slot_elem)
        .and_then(|entry| entry.resolve(&ThemeCatalog::default(), None))
        .map(|(rgb, _alpha)| rgb)
}

fn parse_font_scheme(theme_root: &OoxmlElement) -> ThemeFonts {
    let Some(scheme) = find_first_descendant(theme_root, &XmlNamespace::DrawingMl, "fontScheme")
    else {
        return ThemeFonts::default();
    };
    let mut out = ThemeFonts::default();
    if let Some(major) = find_dml_child(scheme, "majorFont") {
        out.major_latin = read_scheme_typeface(major, "latin");
        out.major_east_asia = read_scheme_typeface(major, "ea");
        out.major_cs = read_scheme_typeface(major, "cs");
        out.major_supplemental = read_supplemental_fonts(major);
    }
    if let Some(minor) = find_dml_child(scheme, "minorFont") {
        out.minor_latin = read_scheme_typeface(minor, "latin");
        out.minor_east_asia = read_scheme_typeface(minor, "ea");
        out.minor_cs = read_scheme_typeface(minor, "cs");
        out.minor_supplemental = read_supplemental_fonts(minor);
    }
    out
}

fn read_scheme_typeface(parent: &OoxmlElement, child_name: &str) -> Option<String> {
    let child = find_dml_child(parent, child_name)?;
    let typeface = dml_attr(child, "typeface")?;
    sanitize_font_name(typeface).map(str::to_owned)
}

fn read_supplemental_fonts(parent: &OoxmlElement) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for node in &parent.children {
        let Some(elem) = node.as_element() else {
            continue;
        };
        if elem.namespace != XmlNamespace::DrawingMl || elem.local_name.as_ref() != "font" {
            continue;
        }
        let Some(script) = dml_attr(elem, "script") else {
            continue;
        };
        let Some(typeface) = dml_attr(elem, "typeface").and_then(sanitize_font_name) else {
            continue;
        };
        if is_iso_script_tag(script) {
            out.insert(script.to_owned(), typeface.to_owned());
        }
    }
    out
}

fn apply_theme_font_lang(
    mut fonts: ThemeFonts,
    settings_root: Option<&OoxmlElement>,
) -> ThemeFonts {
    let Some(settings) = settings_root else {
        return fonts;
    };
    let Some(lang_elem) = find_wml_direct_child(settings, "themeFontLang") else {
        return fonts;
    };
    if let Some(latin_script) = lang_elem.wml_attr("val").and_then(theme_language_script) {
        if let Some(face) = fonts.major_supplemental.get(&latin_script) {
            fonts.major_latin = Some(face.clone());
        }
        if let Some(face) = fonts.minor_supplemental.get(&latin_script) {
            fonts.minor_latin = Some(face.clone());
        }
    }
    if let Some(ea_script) = lang_elem.wml_attr("eastAsia").and_then(east_asian_script) {
        if let Some(face) = fonts.major_supplemental.get(ea_script) {
            fonts.major_east_asia = Some(face.clone());
        }
        if let Some(face) = fonts.minor_supplemental.get(ea_script) {
            fonts.minor_east_asia = Some(face.clone());
        }
    }
    if let Some(bidi_script) = lang_elem.wml_attr("bidi").and_then(theme_language_script) {
        if let Some(face) = fonts.major_supplemental.get(&bidi_script) {
            fonts.major_cs = Some(face.clone());
        }
        if let Some(face) = fonts.minor_supplemental.get(&bidi_script) {
            fonts.minor_cs = Some(face.clone());
        }
    }
    fonts
}

fn east_asian_script(language: &str) -> Option<&'static str> {
    if language.is_empty() || language.len() > 85 {
        return None;
    }
    let lower = language.to_ascii_lowercase();
    let mut parts = lower.split('-');
    match parts.next()? {
        "ja" => Some("Jpan"),
        "ko" => Some("Hang"),
        "zh" => {
            let mut has_hant = false;
            let mut has_hans = false;
            let mut has_trad_region = false;
            for part in parts {
                match part {
                    "hant" => has_hant = true,
                    "hans" => has_hans = true,
                    "tw" | "hk" | "mo" => has_trad_region = true,
                    _ => {}
                }
            }
            if has_hant {
                Some("Hant")
            } else if has_hans {
                Some("Hans")
            } else if has_trad_region {
                Some("Hant")
            } else {
                Some("Hans")
            }
        }
        _ => None,
    }
}

fn theme_language_script(language: &str) -> Option<String> {
    if language.is_empty() || language.len() > 85 {
        return None;
    }
    let lower = language.to_ascii_lowercase();
    let mut parts = lower.split('-');
    let primary = parts.next()?;
    if let Some(second) = parts.next()
        && second.len() == 4
        && second.bytes().all(|b| b.is_ascii_alphabetic())
    {
        let mut chars = second.chars();
        let first = chars.next()?.to_ascii_uppercase();
        let rest: String = chars.collect();
        return Some(format!("{first}{rest}"));
    }
    if let Some(ea) = east_asian_script(language) {
        return Some(ea.to_owned());
    }
    let mapped = match primary {
        "ar" | "fa" | "ur" | "ps" => "Arab",
        "he" | "yi" => "Hebr",
        "dv" => "Thaa",
        "syr" => "Syrc",
        _ => return None,
    };
    Some(mapped.to_owned())
}

fn is_iso_script_tag(script: &str) -> bool {
    let bytes = script.as_bytes();
    bytes.len() == 4
        && bytes[0].is_ascii_uppercase()
        && bytes[1..].iter().all(u8::is_ascii_lowercase)
}

fn sanitize_font_name(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_THEME_FONT_NAME_LEN
        || trimmed.chars().any(char::is_control)
    {
        return None;
    }
    Some(trimmed)
}

fn find_first_descendant<'a>(
    root: &'a OoxmlElement,
    ns: &XmlNamespace,
    local: &str,
) -> Option<&'a OoxmlElement> {
    let mut stack = vec![root];
    let mut visited = 0usize;
    while let Some(node) = stack.pop() {
        if visited >= MAX_THEME_SEARCH_NODES {
            break;
        }
        visited += 1;
        if node.namespace == *ns && node.local_name.as_ref() == local {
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

fn find_dml_child<'a>(parent: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    parent.children.iter().find_map(|node| {
        let ce = node.as_element()?;
        (ce.namespace == XmlNamespace::DrawingMl && ce.local_name.as_ref() == local)
            .then_some(ce.as_ref())
    })
}

fn find_wml_direct_child<'a>(parent: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    parent.children.iter().find_map(|node| {
        let ce = node.as_element()?;
        ce.is_wml(local).then_some(ce.as_ref())
    })
}

fn dml_attr<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    elem.attr(&XmlNamespace::None, local)
        .or_else(|| elem.attr(&XmlNamespace::DrawingMl, local))
}

fn parse_hex_byte(raw: &str) -> Option<u8> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 2 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u8::from_str_radix(trimmed, 16).ok()
}

pub(crate) fn rgb_to_hsl(rgb: RgbColor) -> (f64, f64, f64) {
    let r = f64::from(rgb.r) / 255.0;
    let g = f64::from(rgb.g) / 255.0;
    let b = f64::from(rgb.b) / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    let d = max - min;
    if d == 0.0 {
        return (0.0, 0.0, l);
    }
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let h_raw = if (max - r).abs() <= f64::EPSILON {
        ((g - b) / d) + if g < b { 6.0 } else { 0.0 }
    } else if (max - g).abs() <= f64::EPSILON {
        ((b - r) / d) + 2.0
    } else {
        ((r - g) / d) + 4.0
    };
    (h_raw / 6.0, s, l)
}

pub(crate) fn hsl_to_rgb(h: f64, s: f64, l: f64) -> RgbColor {
    if s <= f64::EPSILON {
        let v = (l.clamp(0.0, 1.0) * 255.0).round() as u8;
        return RgbColor::new(v, v, v);
    }
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let r = hue_channel(p, q, h + 1.0 / 3.0);
    let g = hue_channel(p, q, h);
    let b = hue_channel(p, q, h - 1.0 / 3.0);
    RgbColor::new(
        (r * 255.0).round().clamp(0.0, 255.0) as u8,
        (g * 255.0).round().clamp(0.0, 255.0) as u8,
        (b * 255.0).round().clamp(0.0, 255.0) as u8,
    )
}

fn hue_channel(p: f64, q: f64, t_raw: f64) -> f64 {
    let t = t_raw.rem_euclid(1.0);
    if t < 1.0 / 6.0 {
        p + (q - p) * 6.0 * t
    } else if t < 0.5 {
        q
    } else if t < 2.0 / 3.0 {
        p + (q - p) * (2.0 / 3.0 - t) * 6.0
    } else {
        p
    }
}

fn hash_str(hasher: &mut Sha256, s: &str) {
    hasher.update((s.len() as u64).to_le_bytes());
    hasher.update(s.as_bytes());
}

fn hash_opt_str(hasher: &mut Sha256, opt: Option<&str>) {
    match opt {
        Some(s) => {
            hasher.update([1]);
            hash_str(hasher, s);
        }
        None => hasher.update([0]),
    }
}

#[cfg(test)]
mod tests {
    use rocx_store::{DRAWINGML_NS, WML_NS};
    use sha2::{Digest, Sha256};

    use super::{RgbColor, ThemeCatalog, ThemeColorSlot, apply_theme_tint_shade};
    use crate::tests::build_test_pkg;

    #[test]
    fn rgb_color_slots_fonts_and_hsl_tint_shade_edge_cases() {
        assert_eq!(
            RgbColor::from_hex("1A2B3C"),
            Some(RgbColor::new(0x1A, 0x2B, 0x3C))
        );
        assert_eq!(RgbColor::from_hex("#1A2B3C"), None);
        assert_eq!(RgbColor::from_hex("auto"), None);
        assert_eq!(RgbColor::from_hex("ZZZZZZ"), None);
        assert_eq!(RgbColor::new(0xAB, 0x05, 0xFF).to_hex(), "AB05FF");

        assert_eq!(
            ThemeColorSlot::from_scheme_name("folHlink"),
            Some(ThemeColorSlot::FolHlink)
        );
        assert_eq!(ThemeColorSlot::from_scheme_name("bogus"), None);
        assert_eq!(
            ThemeColorSlot::from_mapping_value("hyperlink"),
            Some(ThemeColorSlot::Hlink)
        );
        assert_eq!(ThemeColorSlot::from_mapping_value("unknown"), None);

        let grey = RgbColor::new(128, 128, 128);
        assert_eq!(apply_theme_tint_shade(grey, None, None), grey);
        assert!(apply_theme_tint_shade(grey, Some("80"), None).r > grey.r);
        assert!(apply_theme_tint_shade(grey, None, Some("80")).r < grey.r);
        let red = RgbColor::new(220, 40, 20);
        let green = RgbColor::new(20, 220, 40);
        let blue = RgbColor::new(20, 40, 220);
        assert!(apply_theme_tint_shade(red, Some("20"), None).r > red.r);
        assert_eq!(apply_theme_tint_shade(red, Some("FF"), None), red);
        assert_eq!(
            apply_theme_tint_shade(green, None, Some("00")),
            RgbColor::new(0, 0, 0)
        );
        assert_eq!(apply_theme_tint_shade(blue, Some("invalid"), None), blue);

        let theme_xml = format!(
            r#"<a:theme xmlns:a="{DRAWINGML_NS}"><a:themeElements>
                <a:clrScheme name="T"><a:dk1><a:srgbClr val="010203"/></a:dk1><a:lt1><a:srgbClr val="FFFFFF"/></a:lt1><a:accent6><a:srgbClr val="102030"/></a:accent6><a:hlink><a:srgbClr val="0000FF"/></a:hlink></a:clrScheme>
                <a:fontScheme name="T"><a:majorFont><a:latin typeface="Aptos Display"/><a:ea typeface="MS Mincho"/><a:cs typeface="Arial"/></a:majorFont><a:minorFont><a:latin typeface="Aptos"/><a:ea typeface="Meiryo"/><a:cs typeface="Tahoma"/></a:minorFont></a:fontScheme>
            </a:themeElements></a:theme>"#
        );
        let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg = build_test_pkg(&doc, &styles, &settings, Some(&theme_xml), None);
        let cat = ThemeCatalog::from_package(&pkg);
        assert_eq!(cat.resolve_font("+mj-lt"), Some("Aptos Display"));
        assert_eq!(cat.resolve_font("+mn-ea"), Some("Meiryo"));
        assert_eq!(cat.resolve_font("+mj-cs"), Some("Arial"));
        assert_eq!(cat.resolve_font("bad"), None);
        assert!(
            cat.resolve_color_with_modifiers("accent6", Some("80"), None)
                .is_some()
        );
        assert!(ThemeCatalog::default().resolve_color("accent1").is_none());

        let mut h = Sha256::new();
        cat.update_hash(&mut h);
        assert_ne!(h.finalize().as_slice(), [0u8; 32]);
    }

    #[test]
    fn fmt_scheme_hsl_sys_colors_and_all_color_transforms() {
        use crate::theme_fmt::{ColorTransformOp, ThemeFmtFill, apply_color_transforms};

        let theme_xml = format!(
            r#"<a:theme xmlns:a="{DRAWINGML_NS}"><a:themeElements>
                <a:clrScheme name="T">
                    <a:dk1><a:sysClr val="highlight" lastClr="0078D7"/></a:dk1>
                    <a:lt1><a:sysClr val="window"/></a:lt1>
                    <a:dk2><a:hslClr hue="7200000" sat="100000" lum="50000"/></a:dk2>
                    <a:lt2><a:sysClr val="infoBk"/></a:lt2>
                    <a:accent1><a:srgbClr val="4472C4"/></a:accent1>
                </a:clrScheme>
                <a:fontScheme name="T"><a:majorFont><a:latin typeface="Calibri"/></a:majorFont><a:minorFont><a:latin typeface="Calibri"/></a:minorFont></a:fontScheme>
                <a:fmtScheme name="Office">
                    <a:fillStyleLst>
                        <a:solidFill><a:schemeClr val="phClr"/></a:solidFill>
                        <a:gradFill><a:gsLst><a:gs pos="0"><a:schemeClr val="phClr"><a:tint val="50000"/></a:schemeClr></a:gs><a:gs pos="100000"><a:schemeClr val="phClr"><a:shade val="50000"/></a:schemeClr></a:gs></a:gsLst><a:lin ang="5400000"/></a:gradFill>
                    </a:fillStyleLst>
                    <a:lnStyleLst>
                        <a:ln w="12700" cap="rnd" cmpd="dbl"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:prstDash val="dash"/><a:round/></a:ln>
                    </a:lnStyleLst>
                    <a:effectStyleLst>
                        <a:effectStyle><a:effectLst><a:outerShdw blurRad="38100" dist="25400" dir="2700000"><a:srgbClr val="000000"><a:alpha val="40000"/></a:srgbClr></a:outerShdw></a:effectLst></a:effectStyle>
                    </a:effectStyleLst>
                    <a:bgFillStyleLst>
                        <a:pattFill prst="pct25"><a:fgClr><a:schemeClr val="phClr"/></a:fgClr><a:bgClr><a:srgbClr val="FFFFFF"/></a:bgClr></a:pattFill>
                    </a:bgFillStyleLst>
                </a:fmtScheme>
            </a:themeElements></a:theme>"#
        );
        let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg = build_test_pkg(&doc, &styles, &settings, Some(&theme_xml), None);
        let cat = ThemeCatalog::from_package(&pkg);

        assert_eq!(cat.resolve_color("dk1"), Some(RgbColor::new(0x00, 0x78, 0xD7)));
        assert_eq!(cat.resolve_color("lt1"), Some(RgbColor::new(0xFF, 0xFF, 0xFF)));
        // Hue 120deg (7_200_000 / 60_000), Sat 100%, Lum 50% -> pure green (0, 255, 0)
        assert_eq!(cat.resolve_color("dk2"), Some(RgbColor::new(0x00, 0xFF, 0x00)));

        let ph = Some((RgbColor::new(0x44, 0x72, 0xC4), 0.9));
        let Some(ThemeFmtFill::Solid(entry)) = cat.fmt_scheme().fill_by_idx(1) else {
            panic!("expected fill index 1");
        };
        assert_eq!(entry.resolve(&cat, ph), ph);
        assert!(matches!(cat.fmt_scheme().fill_by_idx(2), Some(ThemeFmtFill::LinearGrad { .. })));
        assert!(matches!(cat.fmt_scheme().fill_by_idx(1001), Some(ThemeFmtFill::Pattern { .. })));
        assert!(cat.fmt_scheme().fill_by_idx(0).is_none());
        assert_eq!(cat.fmt_scheme().line_by_idx(1).map(|l| l.width_emu), Some(12700));
        assert!(cat.fmt_scheme().effect_by_idx(1).and_then(|e| e.outer_shadow.as_ref()).is_some());

        // Exercise remaining ColorTransformOp variants including inv, comp, gray, gamma, invGamma, red/green/blue, hue/sat/lum, alpha.
        let ops = [
            ColorTransformOp::Hue(14_400_000),
            ColorTransformOp::HueOff(1_800_000),
            ColorTransformOp::HueMod(50_000),
            ColorTransformOp::Sat(80_000),
            ColorTransformOp::SatOff(5_000),
            ColorTransformOp::SatMod(90_000),
            ColorTransformOp::Lum(50_000),
            ColorTransformOp::LumOff(5_000),
            ColorTransformOp::LumMod(90_000),
            ColorTransformOp::Comp,
            ColorTransformOp::Red(50_000),
            ColorTransformOp::RedOff(10_000),
            ColorTransformOp::RedMod(80_000),
            ColorTransformOp::Green(40_000),
            ColorTransformOp::GreenOff(10_000),
            ColorTransformOp::GreenMod(120_000),
            ColorTransformOp::Blue(60_000),
            ColorTransformOp::BlueOff(-5_000),
            ColorTransformOp::BlueMod(90_000),
            ColorTransformOp::Gamma,
            ColorTransformOp::InvGamma,
            ColorTransformOp::Inv,
            ColorTransformOp::Gray,
            ColorTransformOp::Alpha(80_000),
            ColorTransformOp::AlphaOff(-10_000),
            ColorTransformOp::AlphaMod(50_000),
        ];
        let (out_rgb, out_alpha) = apply_color_transforms(RgbColor::new(100, 150, 200), 1.0, &ops);
        assert_eq!(out_rgb.r, out_rgb.g);
        assert_eq!(out_rgb.g, out_rgb.b);
        assert!((out_alpha - 0.35).abs() < 1e-4);
        assert_eq!(cat.resolve_color("lt2"), Some(RgbColor::new(0xFF, 0xFF, 0xE1)));
    }
}
