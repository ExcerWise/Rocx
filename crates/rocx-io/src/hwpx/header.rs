//! Hancom HWPX (KS X 6101 / OWPML) `Contents/header.xml` resource table parser and builder.
//!
//! Parses and serializes `<hh:head>` / `<hh:refList>` tables (`fontfaces`, `borderFills`,
//! `charProperties`, `tabProperties`, `numberings`, `bullets`, `paraProperties`, `styles`)
//! with deterministic XML output, deduplicated interning, and bounded resource limits.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::hash::Hash;

use rocx_contracts::ResourceLimits;
use rocx_store::{
    RawXmlElement, RawXmlNode, XmlNamespace, escape_xml, escape_xml_attr, parse_i32_bytes,
    parse_i64_bytes, read_xml_bounded,
};

use super::package::{HWPX_HC_NS, HWPX_HH_NS, HWPX_HP_NS, HWPX_HS_NS, map_store_error};
use super::units::{format_hwpx_color, parse_hwpx_color};
use crate::limits::MAX_HWPX_STYLES;
use crate::{CancellationToken, IoError};

const HWPML_NS_PREFIX: &str = "http://www.hancom.co.kr/hwpml/";
const DEFAULT_SCRIPT_LANGS: [&str; 7] = [
    "HANGUL", "LATIN", "HANJA", "JAPANESE", "OTHER", "SYMBOL", "USER",
];

/// Single font face entry declared under `<hh:fontfaces>` for a script bucket.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct HwpxFontFace {
    /// Zero-based font identifier within its script `lang` bucket.
    pub id: u32,
    /// Script category (`"HANGUL"`, `"LATIN"`, `"HANJA"`, `"JAPANESE"`, `"OTHER"`, `"SYMBOL"`, `"USER"`).
    pub lang: String,
    /// Font family display name (for example `"Malgun Gothic"` or `"Calibri"`).
    pub face: String,
}

/// One border edge specification inside [`HwpxBorderFill`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HwpxBorderSide {
    /// Border stroke style (for example `"NONE"`, `"SOLID"`, `"DASH"`, `"DOT"`, `"DOUBLE_SLIM"`).
    pub line_type: String,
    /// Stroke width string in millimeters (for example `"0.1 mm"` or `"0.12 mm"`).
    pub width_mm: String,
    /// Optional uppercase 6-hex RGB color string (`"RRGGBB"`), or `None` for `"none"`.
    pub color: Option<String>,
}

impl Default for HwpxBorderSide {
    fn default() -> Self {
        Self {
            line_type: "NONE".to_owned(),
            width_mm: "0.1 mm".to_owned(),
            color: None,
        }
    }
}

/// Paragraph/table border and background fill definition (`<hh:borderFill>`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct HwpxBorderFill {
    /// One-based border-fill identifier (`>= 1`).
    pub id: u32,
    /// Left border specification.
    pub left: HwpxBorderSide,
    /// Right border specification.
    pub right: HwpxBorderSide,
    /// Top border specification.
    pub top: HwpxBorderSide,
    /// Bottom border specification.
    pub bottom: HwpxBorderSide,
    /// Optional background fill uppercase 6-hex RGB color (`"RRGGBB"`).
    pub bg_color: Option<String>,
}

/// Character run property definition (`<hh:charPr>`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HwpxCharPr {
    /// Character property identifier (`0` is default normal character formatting).
    pub id: u32,
    /// Font size in HWPUNIT (`1 pt = 100 HWPUNIT`, default `1000` = `10 pt`).
    pub height_hu: i64,
    /// Optional foreground text color (`"RRGGBB"`).
    pub text_color: Option<String>,
    /// Optional highlight/shading background color (`"RRGGBB"`).
    pub shade_color: Option<String>,
    /// Bold flag (`<hh:bold/>`).
    pub bold: bool,
    /// Italic flag (`<hh:italic/>`).
    pub italic: bool,
    /// Underline type (`"NONE"`, `"BOTTOM"`, `"CENTER"`, `"TOP"`).
    pub underline_type: String,
    /// Optional underline color (`"RRGGBB"`).
    pub underline_color: Option<String>,
    /// Strikeout shape (`"NONE"`, `"SOLID"`, etc.).
    pub strikeout_shape: String,
    /// Optional strikeout color (`"RRGGBB"`).
    pub strikeout_color: Option<String>,
    /// Superscript flag (`<hh:supscript/>`).
    pub superscript: bool,
    /// Subscript flag (`<hh:subscript/>`).
    pub subscript: bool,
    /// Font ID reference in the `"HANGUL"` script table.
    pub font_ref_hangul: u32,
    /// Font ID reference in the `"LATIN"` script table.
    pub font_ref_latin: u32,
    /// Hangul character spacing percentage (`-50..=50`, default `0`).
    pub spacing_hangul: i32,
    /// Hangul horizontal width ratio percentage (default `100`).
    pub ratio_hangul: u32,
}

impl Default for HwpxCharPr {
    fn default() -> Self {
        Self {
            id: 0,
            height_hu: 1000,
            text_color: Some("000000".to_owned()),
            shade_color: None,
            bold: false,
            italic: false,
            underline_type: "NONE".to_owned(),
            underline_color: None,
            strikeout_shape: "NONE".to_owned(),
            strikeout_color: None,
            superscript: false,
            subscript: false,
            font_ref_hangul: 0,
            font_ref_latin: 0,
            spacing_hangul: 0,
            ratio_hangul: 100,
        }
    }
}

/// Single tab stop entry (`<hh:tabItem>`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HwpxTabItem {
    /// Tab position in HWPUNIT.
    pub pos_hu: i64,
    /// Tab alignment (`"LEFT"`, `"RIGHT"`, `"CENTER"`, `"DECIMAL"`).
    pub align: String,
    /// Tab leader style (`"NONE"`, `"DOT"`, `"DASH"`, `"SOLID"`).
    pub leader: String,
}

impl Default for HwpxTabItem {
    fn default() -> Self {
        Self {
            pos_hu: 0,
            align: "LEFT".to_owned(),
            leader: "NONE".to_owned(),
        }
    }
}

/// Tab stop property table entry (`<hh:tabPr>`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct HwpxTabPr {
    /// Tab property identifier.
    pub id: u32,
    /// Whether an automatic left tab stop is inserted at paragraph indent.
    pub auto_tab_left: bool,
    /// Whether an automatic right tab stop is inserted at paragraph right margin.
    pub auto_tab_right: bool,
    /// Explicit tab stop items.
    pub items: Vec<HwpxTabItem>,
}

/// One level definition inside a numbered list format (`<hh:paraHead>` under `<hh:numbering>`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HwpxNumberingLevel {
    /// List level (`1..=10`).
    pub level: u8,
    /// Starting ordinal for this level.
    pub start: u32,
    /// KS X 6101 number format (`"DIGIT"`, `"ROMAN_CAPITAL"`, `"LATIN_SMALL"`, `"HANGUL_SYLLABLE"`, etc.).
    pub num_format: String,
    /// Display template text (for example `"^1."`).
    pub text: String,
    /// Alignment (`"LEFT"`, `"CENTER"`, `"RIGHT"`).
    pub align: String,
}

impl Default for HwpxNumberingLevel {
    fn default() -> Self {
        Self {
            level: 1,
            start: 1,
            num_format: "DIGIT".to_owned(),
            text: String::new(),
            align: "LEFT".to_owned(),
        }
    }
}

/// Numbered list definition (`<hh:numbering>`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct HwpxNumbering {
    /// Numbering definition identifier (`>= 1`).
    pub id: u32,
    /// Initial start value.
    pub start: u32,
    /// Level definitions.
    pub levels: Vec<HwpxNumberingLevel>,
}

/// Bulleted list definition (`<hh:bullet>`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct HwpxBullet {
    /// Bullet definition identifier (`>= 1`).
    pub id: u32,
    /// Bullet glyph character attribute (`char`).
    pub char_text: String,
    /// Inner `<hh:paraHead>` template text.
    pub level_text: String,
}

/// Paragraph property definition (`<hh:paraPr>`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HwpxParaPr {
    /// Paragraph property identifier (`0` is default normal paragraph formatting).
    pub id: u32,
    /// Horizontal alignment (`"JUSTIFY"`, `"LEFT"`, `"RIGHT"`, `"CENTER"`, `"DISTRIBUTE"`).
    pub align: String,
    /// Left margin in HWPUNIT.
    pub left_margin_hu: i64,
    /// Right margin in HWPUNIT.
    pub right_margin_hu: i64,
    /// First-line indent (positive) or hanging indent (negative) in HWPUNIT.
    pub indent_hu: i64,
    /// Space before paragraph in HWPUNIT.
    pub prev_spacing_hu: i64,
    /// Space after paragraph in HWPUNIT.
    pub next_spacing_hu: i64,
    /// Line spacing mode (`"PERCENT"`, `"FIXED"`, `"BETWEEN_LINES"`, `"AT_LEAST"`).
    pub line_spacing_type: String,
    /// Line spacing value (percentage or HWPUNIT depending on `line_spacing_type`).
    pub line_spacing_value: i64,
    /// Referenced `<hh:borderFill>` ID (`0` when unreferenced).
    pub border_fill_id_ref: u32,
    /// Referenced `<hh:tabPr>` ID.
    pub tab_pr_id_ref: u32,
    /// Heading/numbering type (`"NONE"`, `"OUTLINE"`, `"NUMBER"`, `"BULLET"`).
    pub heading_type: String,
    /// Referenced numbering or bullet ID (`0` when `heading_type == "NONE"`).
    pub heading_id_ref: u32,
    /// Zero-based outline/list level.
    pub heading_level: u8,
    /// Keep with next paragraph (`keepWithNext`).
    pub keep_with_next: bool,
    /// Keep all lines of paragraph together (`keepLines`).
    pub keep_lines: bool,
    /// Force page break before paragraph (`pageBreakBefore`).
    pub page_break_before: bool,
    /// Widow/orphan control (`widowOrphan`).
    pub widow_orphan: bool,
}

impl Default for HwpxParaPr {
    fn default() -> Self {
        Self {
            id: 0,
            align: "JUSTIFY".to_owned(),
            left_margin_hu: 0,
            right_margin_hu: 0,
            indent_hu: 0,
            prev_spacing_hu: 0,
            next_spacing_hu: 0,
            line_spacing_type: "PERCENT".to_owned(),
            line_spacing_value: 160,
            border_fill_id_ref: 2,
            tab_pr_id_ref: 0,
            heading_type: "NONE".to_owned(),
            heading_id_ref: 0,
            heading_level: 0,
            keep_with_next: false,
            keep_lines: false,
            page_break_before: false,
            widow_orphan: false,
        }
    }
}

/// Named paragraph or character style (`<hh:style>`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HwpxStyle {
    /// Style identifier (`0` is `"바탕글"` / `"Normal"`).
    pub id: u32,
    /// Style kind (`"PARA"` or `"CHAR"`).
    pub style_type: String,
    /// Localized Korean/display style name.
    pub name: String,
    /// English style name.
    pub eng_name: String,
    /// Referenced `<hh:paraPr>` ID.
    pub para_pr_id_ref: u32,
    /// Referenced `<hh:charPr>` ID.
    pub char_pr_id_ref: u32,
    /// Referenced next-paragraph `<hh:style>` ID.
    pub next_style_id_ref: u32,
}

impl Default for HwpxStyle {
    fn default() -> Self {
        Self {
            id: 0,
            style_type: "PARA".to_owned(),
            name: "바탕글".to_owned(),
            eng_name: "Normal".to_owned(),
            para_pr_id_ref: 0,
            char_pr_id_ref: 0,
            next_style_id_ref: 0,
        }
    }
}

/// Parsed resource tables from HWPX `Contents/header.xml` (`<hh:head>` / `<hh:refList>`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HwpxHeader {
    /// Font face names grouped by script bucket (`lang` -> `id` -> `face`).
    pub font_faces: BTreeMap<String, BTreeMap<u32, String>>,
    /// Border and fill definitions keyed by `id`.
    pub border_fills: BTreeMap<u32, HwpxBorderFill>,
    /// Character property definitions keyed by `id`.
    pub char_props: BTreeMap<u32, HwpxCharPr>,
    /// Tab stop definitions keyed by `id`.
    pub tab_props: BTreeMap<u32, HwpxTabPr>,
    /// Numbered list definitions keyed by `id`.
    pub numberings: BTreeMap<u32, HwpxNumbering>,
    /// Bulleted list definitions keyed by `id`.
    pub bullets: BTreeMap<u32, HwpxBullet>,
    /// Paragraph property definitions keyed by `id`.
    pub para_props: BTreeMap<u32, HwpxParaPr>,
    /// Style definitions keyed by `id`.
    pub styles: BTreeMap<u32, HwpxStyle>,
}

impl HwpxHeader {
    /// Looks up a font family name by script category (`lang`) and zero-based `id`.
    #[must_use]
    pub fn font_name(&self, lang: &str, id: u32) -> Option<&str> {
        let bucket = self
            .font_faces
            .get(lang)
            .or_else(|| self.font_faces.get(&lang.to_ascii_uppercase()))?;
        bucket.get(&id).map(String::as_str)
    }

    /// Looks up a [`HwpxCharPr`] by `id`.
    #[must_use]
    pub fn char_pr(&self, id: u32) -> Option<&HwpxCharPr> {
        self.char_props.get(&id)
    }

    /// Looks up a [`HwpxParaPr`] by `id`.
    #[must_use]
    pub fn para_pr(&self, id: u32) -> Option<&HwpxParaPr> {
        self.para_props.get(&id)
    }

    /// Looks up a [`HwpxBorderFill`] by `id`.
    #[must_use]
    pub fn border_fill(&self, id: u32) -> Option<&HwpxBorderFill> {
        self.border_fills.get(&id)
    }

    /// Looks up a [`HwpxTabPr`] by `id`.
    #[must_use]
    pub fn tab_pr(&self, id: u32) -> Option<&HwpxTabPr> {
        self.tab_props.get(&id)
    }

    /// Looks up a [`HwpxNumbering`] by `id`.
    #[must_use]
    pub fn numbering(&self, id: u32) -> Option<&HwpxNumbering> {
        self.numberings.get(&id)
    }

    /// Looks up a [`HwpxBullet`] by `id`.
    #[must_use]
    pub fn bullet(&self, id: u32) -> Option<&HwpxBullet> {
        self.bullets.get(&id)
    }

    /// Looks up a [`HwpxStyle`] by `id`.
    #[must_use]
    pub fn style(&self, id: u32) -> Option<&HwpxStyle> {
        self.styles.get(&id)
    }

    fn total_resource_count(&self) -> usize {
        let fonts: usize = self.font_faces.values().map(BTreeMap::len).sum();
        fonts
            .saturating_add(self.border_fills.len())
            .saturating_add(self.char_props.len())
            .saturating_add(self.tab_props.len())
            .saturating_add(self.numberings.len())
            .saturating_add(self.bullets.len())
            .saturating_add(self.para_props.len())
            .saturating_add(self.styles.len())
    }
}

mod one_char_pr;
pub use self::one_char_pr::parse_hwpx_header;
use self::one_char_pr::{
    bool_01, check_style_budget, esc_attr, esc_text, intern_into, normalize_border_fill,
    normalize_char_pr,
};

mod xml;
use self::xml::{
    write_border_fills_xml, write_bullets_xml, write_char_props_xml, write_fontfaces_xml,
    write_numberings_xml, write_para_props_xml, write_styles_xml, write_tab_props_xml,
};

trait HasHwpxId {
    fn id_mut(&mut self) -> &mut u32;
}

impl HasHwpxId for HwpxBorderFill {
    fn id_mut(&mut self) -> &mut u32 {
        &mut self.id
    }
}

impl HasHwpxId for HwpxCharPr {
    fn id_mut(&mut self) -> &mut u32 {
        &mut self.id
    }
}

impl HasHwpxId for HwpxTabPr {
    fn id_mut(&mut self) -> &mut u32 {
        &mut self.id
    }
}

impl HasHwpxId for HwpxNumbering {
    fn id_mut(&mut self) -> &mut u32 {
        &mut self.id
    }
}

impl HasHwpxId for HwpxBullet {
    fn id_mut(&mut self) -> &mut u32 {
        &mut self.id
    }
}

impl HasHwpxId for HwpxParaPr {
    fn id_mut(&mut self) -> &mut u32 {
        &mut self.id
    }
}

impl HasHwpxId for HwpxStyle {
    fn id_mut(&mut self) -> &mut u32 {
        &mut self.id
    }
}

/// Deduplicating builder and deterministic serializer for HWPX `Contents/header.xml`.
#[derive(Debug, Clone)]
pub struct HwpxHeaderBuilder {
    header: HwpxHeader,
    border_fill_index: HashMap<HwpxBorderFill, u32>,
    char_pr_index: HashMap<HwpxCharPr, u32>,
    tab_pr_index: HashMap<HwpxTabPr, u32>,
    numbering_index: HashMap<HwpxNumbering, u32>,
    bullet_index: HashMap<HwpxBullet, u32>,
    para_pr_index: HashMap<HwpxParaPr, u32>,
    style_index: HashMap<HwpxStyle, u32>,
}

impl Default for HwpxHeaderBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl HwpxHeaderBuilder {
    /// Creates a new [`HwpxHeaderBuilder`] seeded with required Hancom default resource entries.
    #[must_use]
    pub fn new() -> Self {
        let mut builder = Self {
            header: HwpxHeader::default(),
            border_fill_index: HashMap::new(),
            char_pr_index: HashMap::new(),
            tab_pr_index: HashMap::new(),
            numbering_index: HashMap::new(),
            bullet_index: HashMap::new(),
            para_pr_index: HashMap::new(),
            style_index: HashMap::new(),
        };
        builder.seed_defaults();
        builder
    }

    fn seed_defaults(&mut self) {
        for lang in DEFAULT_SCRIPT_LANGS {
            let face = if lang == "LATIN" || lang == "SYMBOL" {
                "Calibri"
            } else {
                "Malgun Gothic"
            };
            let _ = self.intern_font(lang, face);
        }

        // id 1: transparent / no border
        let _ = self.intern_border_fill(HwpxBorderFill::default());
        // id 2: plain white fill with no border
        let _ = self.intern_border_fill(HwpxBorderFill {
            bg_color: Some("FFFFFF".to_owned()),
            ..HwpxBorderFill::default()
        });

        let _ = self.intern_char_pr(HwpxCharPr::default());
        let _ = self.intern_tab_pr(HwpxTabPr::default());
        let _ = self.intern_para_pr(HwpxParaPr::default());
        let _ = self.intern_style(HwpxStyle::default());
    }

    /// Returns a shared reference to the accumulated [`HwpxHeader`].
    #[must_use]
    pub fn header(&self) -> &HwpxHeader {
        &self.header
    }

    /// Consumes the builder and returns the accumulated [`HwpxHeader`].
    #[must_use]
    pub fn into_header(self) -> HwpxHeader {
        self.header
    }

    /// Interns a font face under `lang` and returns its existing or newly allocated ID.
    ///
    /// # Errors
    ///
    /// Returns [`IoError::InvalidInput`] if `lang` or `face` is empty/whitespace, or
    /// [`IoError::LimitExceeded`] if total resource entries reach [`MAX_HWPX_STYLES`].
    pub fn intern_font(&mut self, lang: &str, face: &str) -> Result<u32, IoError> {
        let lang_key = lang.trim().to_ascii_uppercase();
        if lang_key.is_empty() {
            return Err(IoError::InvalidInput(
                "HWPX font language bucket cannot be empty".to_owned(),
            ));
        }
        if face.trim().is_empty() {
            return Err(IoError::InvalidInput(
                "HWPX font face name cannot be empty".to_owned(),
            ));
        }

        if let Some(bucket) = self.header.font_faces.get(&lang_key)
            && let Some((&id, _)) = bucket
                .iter()
                .find(|(_, existing)| existing.as_str() == face)
        {
            return Ok(id);
        }

        check_style_budget(self.header.total_resource_count())?;
        let bucket = self.header.font_faces.entry(lang_key).or_default();
        let next_id = match bucket.keys().next_back() {
            Some(&max_id) => max_id
                .checked_add(1)
                .ok_or_else(|| IoError::Hwpx("HWPX font ID overflow".to_owned()))?,
            None => 0,
        };
        bucket.insert(next_id, face.to_owned());
        Ok(next_id)
    }

    /// Interns a border/fill definition (assigning IDs `>= 1`) and returns its ID.
    pub fn intern_border_fill(&mut self, mut spec: HwpxBorderFill) -> Result<u32, IoError> {
        normalize_border_fill(&mut spec);
        let total = self.header.total_resource_count();
        intern_into(
            &mut self.header.border_fills,
            &mut self.border_fill_index,
            total,
            1,
            spec,
        )
    }

    /// Interns a character property definition and returns its ID.
    pub fn intern_char_pr(&mut self, mut spec: HwpxCharPr) -> Result<u32, IoError> {
        normalize_char_pr(&mut spec);
        let total = self.header.total_resource_count();
        intern_into(
            &mut self.header.char_props,
            &mut self.char_pr_index,
            total,
            0,
            spec,
        )
    }

    /// Interns a tab property definition and returns its ID.
    pub fn intern_tab_pr(&mut self, spec: HwpxTabPr) -> Result<u32, IoError> {
        let total = self.header.total_resource_count();
        intern_into(
            &mut self.header.tab_props,
            &mut self.tab_pr_index,
            total,
            0,
            spec,
        )
    }

    /// Interns a numbering definition (assigning IDs `>= 1`) and returns its ID.
    pub fn intern_numbering(&mut self, spec: HwpxNumbering) -> Result<u32, IoError> {
        let total = self.header.total_resource_count();
        intern_into(
            &mut self.header.numberings,
            &mut self.numbering_index,
            total,
            1,
            spec,
        )
    }

    /// Interns a bullet definition (assigning IDs `>= 1`) and returns its ID.
    pub fn intern_bullet(&mut self, spec: HwpxBullet) -> Result<u32, IoError> {
        let total = self.header.total_resource_count();
        intern_into(
            &mut self.header.bullets,
            &mut self.bullet_index,
            total,
            1,
            spec,
        )
    }

    /// Interns a paragraph property definition and returns its ID.
    pub fn intern_para_pr(&mut self, spec: HwpxParaPr) -> Result<u32, IoError> {
        let total = self.header.total_resource_count();
        intern_into(
            &mut self.header.para_props,
            &mut self.para_pr_index,
            total,
            0,
            spec,
        )
    }

    /// Interns a style definition and returns its ID.
    pub fn intern_style(&mut self, spec: HwpxStyle) -> Result<u32, IoError> {
        let total = self.header.total_resource_count();
        intern_into(
            &mut self.header.styles,
            &mut self.style_index,
            total,
            0,
            spec,
        )
    }

    /// Serializes all header tables into deterministic KS X 6101 `<hh:head>` XML with `secCnt="1"`.
    ///
    /// # Errors
    ///
    /// Returns [`IoError::Store`] if any attribute or text string contains invalid XML 1.0 characters.
    pub fn to_xml(&self) -> Result<String, IoError> {
        self.to_xml_with_section_count(1)
    }

    /// Serializes all header tables into deterministic KS X 6101 `<hh:head>` XML with the given section count.
    ///
    /// # Errors
    ///
    /// Returns [`IoError::Store`] if any attribute or text string contains invalid XML 1.0 characters.
    pub fn to_xml_with_section_count(&self, sec_cnt: usize) -> Result<String, IoError> {
        let sec_cnt = sec_cnt.max(1);
        let mut xml = String::with_capacity(4096);
        xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        let _ = writeln!(
            xml,
            "<hh:head xmlns:hh=\"{HWPX_HH_NS}\" xmlns:hc=\"{HWPX_HC_NS}\" xmlns:hp=\"{HWPX_HP_NS}\" xmlns:hs=\"{HWPX_HS_NS}\" version=\"1.4\" secCnt=\"{sec_cnt}\">"
        );
        xml.push_str("  <hh:beginNum page=\"1\" footnote=\"1\" endnote=\"1\" pic=\"1\" tbl=\"1\" equation=\"1\"/>\n");
        xml.push_str("  <hh:refList>\n");

        write_fontfaces_xml(&mut xml, &self.header.font_faces)?;
        write_border_fills_xml(&mut xml, &self.header.border_fills)?;
        write_char_props_xml(&mut xml, &self.header.char_props)?;
        write_tab_props_xml(&mut xml, &self.header.tab_props)?;
        if !self.header.numberings.is_empty() {
            write_numberings_xml(&mut xml, &self.header.numberings)?;
        }
        if !self.header.bullets.is_empty() {
            write_bullets_xml(&mut xml, &self.header.bullets)?;
        }
        write_para_props_xml(&mut xml, &self.header.para_props)?;
        write_styles_xml(&mut xml, &self.header.styles)?;

        xml.push_str("  </hh:refList>\n");
        xml.push_str("</hh:head>\n");
        Ok(xml)
    }
}

#[cfg(test)]
mod tests;
