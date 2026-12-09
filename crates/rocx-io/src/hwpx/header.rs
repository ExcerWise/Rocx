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

fn is_hwpx_ns(ns: &XmlNamespace) -> bool {
    *ns == XmlNamespace::None || ns.as_str().starts_with(HWPML_NS_PREFIX)
}

fn is_hwpx_elem(elem: &RawXmlElement, local_name: &str) -> bool {
    elem.local_name.as_ref() == local_name && is_hwpx_ns(&elem.namespace)
}

fn hwpx_attr<'a>(elem: &'a RawXmlElement, local_name: &str) -> Option<&'a str> {
    elem.attributes
        .iter()
        .find(|attr| attr.local_name.as_ref() == local_name && is_hwpx_ns(&attr.namespace))
        .map(|attr| attr.value.as_ref())
}

fn child_elements(elem: &RawXmlElement) -> impl Iterator<Item = &RawXmlElement> {
    elem.children.iter().filter_map(|node| match node {
        RawXmlNode::Element(ce) => Some(ce),
        RawXmlNode::Text(_) => None,
    })
}

fn find_child<'a>(elem: &'a RawXmlElement, local_name: &str) -> Option<&'a RawXmlElement> {
    child_elements(elem).find(|ce| is_hwpx_elem(ce, local_name))
}

fn elem_text(elem: &RawXmlElement) -> String {
    let mut out = String::new();
    for node in &elem.children {
        if let RawXmlNode::Text(text) = node {
            out.push_str(text);
        }
    }
    out
}

fn parse_i64_attr(elem: &RawXmlElement, attr: &str, default: i64) -> Result<i64, IoError> {
    let Some(raw) = hwpx_attr(elem, attr) else {
        return Ok(default);
    };
    let trimmed = raw.trim();
    parse_i64_bytes(trimmed.as_bytes()).ok_or_else(|| {
        IoError::Hwpx(format!(
            "invalid integer `{trimmed}` for `<{}>/@{attr}`",
            elem.local_name
        ))
    })
}

fn parse_i32_attr(elem: &RawXmlElement, attr: &str, default: i32) -> Result<i32, IoError> {
    let Some(raw) = hwpx_attr(elem, attr) else {
        return Ok(default);
    };
    let trimmed = raw.trim();
    parse_i32_bytes(trimmed.as_bytes()).ok_or_else(|| {
        IoError::Hwpx(format!(
            "invalid i32 `{trimmed}` for `<{}>/@{attr}`",
            elem.local_name
        ))
    })
}

fn parse_u32_attr(elem: &RawXmlElement, attr: &str, default: u32) -> Result<u32, IoError> {
    let Some(raw) = hwpx_attr(elem, attr) else {
        return Ok(default);
    };
    let trimmed = raw.trim();
    trimmed.parse::<u32>().map_err(|_| {
        IoError::Hwpx(format!(
            "invalid u32 `{trimmed}` for `<{}>/@{attr}`",
            elem.local_name
        ))
    })
}

fn require_u32_attr(elem: &RawXmlElement, attr: &str) -> Result<u32, IoError> {
    let Some(raw) = hwpx_attr(elem, attr) else {
        return Err(IoError::Hwpx(format!(
            "missing required attribute `@{attr}` on `<{}>`",
            elem.local_name
        )));
    };
    let trimmed = raw.trim();
    trimmed.parse::<u32>().map_err(|_| {
        IoError::Hwpx(format!(
            "invalid u32 `{trimmed}` for `<{}>/@{attr}`",
            elem.local_name
        ))
    })
}

fn parse_u8_attr(elem: &RawXmlElement, attr: &str, default: u8) -> Result<u8, IoError> {
    let Some(raw) = hwpx_attr(elem, attr) else {
        return Ok(default);
    };
    let trimmed = raw.trim();
    trimmed.parse::<u8>().map_err(|_| {
        IoError::Hwpx(format!(
            "invalid u8 `{trimmed}` for `<{}>/@{attr}`",
            elem.local_name
        ))
    })
}

fn parse_bool_attr(elem: &RawXmlElement, attr: &str, default: bool) -> bool {
    let Some(raw) = hwpx_attr(elem, attr) else {
        return default;
    };
    let trimmed = raw.trim();
    if trimmed == "1" || trimmed.eq_ignore_ascii_case("true") {
        true
    } else if trimmed == "0" || trimmed.eq_ignore_ascii_case("false") {
        false
    } else {
        default
    }
}

fn parse_flag_child(elem: &RawXmlElement, names: &[&str]) -> bool {
    child_elements(elem)
        .find(|ce| names.iter().any(|name| is_hwpx_elem(ce, name)))
        .is_some_and(|ce| parse_bool_attr(ce, "value", true))
}

fn bump_resource_count(count: &mut usize) -> Result<(), IoError> {
    *count = count.saturating_add(1);
    if *count > MAX_HWPX_STYLES {
        return Err(IoError::LimitExceeded(format!(
            "HWPX header resource entries exceed MAX_HWPX_STYLES {MAX_HWPX_STYLES}"
        )));
    }
    Ok(())
}

fn parse_fontfaces(
    elem: &RawXmlElement,
    header: &mut HwpxHeader,
    count: &mut usize,
    cancel: &CancellationToken,
) -> Result<(), IoError> {
    for face_group in child_elements(elem).filter(|ce| is_hwpx_elem(ce, "fontface")) {
        cancel.check()?;
        let lang = hwpx_attr(face_group, "lang")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| IoError::Hwpx("`<hh:fontface>` missing `@lang`".to_owned()))?
            .to_ascii_uppercase();
        let bucket = header.font_faces.entry(lang).or_default();
        for font_elem in child_elements(face_group).filter(|ce| is_hwpx_elem(ce, "font")) {
            cancel.check()?;
            bump_resource_count(count)?;
            let id = require_u32_attr(font_elem, "id")?;
            let face = hwpx_attr(font_elem, "face").unwrap_or_default().to_owned();
            bucket.insert(id, face);
        }
    }
    Ok(())
}

fn parse_border_side(elem: Option<&RawXmlElement>) -> HwpxBorderSide {
    let Some(side_elem) = elem else {
        return HwpxBorderSide::default();
    };
    HwpxBorderSide {
        line_type: hwpx_attr(side_elem, "type").unwrap_or("NONE").to_owned(),
        width_mm: hwpx_attr(side_elem, "width").unwrap_or("0.1 mm").to_owned(),
        color: hwpx_attr(side_elem, "color").and_then(parse_hwpx_color),
    }
}

fn parse_one_border_fill(elem: &RawXmlElement) -> Result<HwpxBorderFill, IoError> {
    let id = require_u32_attr(elem, "id")?;
    let bg_color = find_child(elem, "fillBrush")
        .and_then(|fb| find_child(fb, "winBrush"))
        .and_then(|wb| hwpx_attr(wb, "faceColor"))
        .and_then(parse_hwpx_color);

    Ok(HwpxBorderFill {
        id,
        left: parse_border_side(find_child(elem, "leftBorder")),
        right: parse_border_side(find_child(elem, "rightBorder")),
        top: parse_border_side(find_child(elem, "topBorder")),
        bottom: parse_border_side(find_child(elem, "bottomBorder")),
        bg_color,
    })
}

fn parse_border_fills(
    elem: &RawXmlElement,
    header: &mut HwpxHeader,
    count: &mut usize,
    cancel: &CancellationToken,
) -> Result<(), IoError> {
    for bf_elem in child_elements(elem).filter(|ce| is_hwpx_elem(ce, "borderFill")) {
        cancel.check()?;
        bump_resource_count(count)?;
        let bf = parse_one_border_fill(bf_elem)?;
        header.border_fills.insert(bf.id, bf);
    }
    Ok(())
}

fn parse_one_char_pr(elem: &RawXmlElement) -> Result<HwpxCharPr, IoError> {
    let id = require_u32_attr(elem, "id")?;
    let height_hu = parse_i64_attr(elem, "height", 1000)?;
    let text_color = hwpx_attr(elem, "textColor").and_then(parse_hwpx_color);
    let shade_color = hwpx_attr(elem, "shadeColor").and_then(parse_hwpx_color);

    let font_ref = find_child(elem, "fontRef");
    let font_ref_hangul = font_ref
        .map(|fr| parse_u32_attr(fr, "hangul", 0))
        .transpose()?
        .unwrap_or(0);
    let font_ref_latin = font_ref
        .map(|fr| parse_u32_attr(fr, "latin", 0))
        .transpose()?
        .unwrap_or(0);

    let spacing_hangul = find_child(elem, "spacing")
        .map(|sp| parse_i32_attr(sp, "hangul", 0))
        .transpose()?
        .unwrap_or(0);
    let ratio_hangul = find_child(elem, "ratio")
        .map(|rt| parse_u32_attr(rt, "hangul", 100))
        .transpose()?
        .unwrap_or(100);

    let underline = find_child(elem, "underline");
    let underline_type = underline
        .and_then(|ul| hwpx_attr(ul, "type"))
        .unwrap_or("NONE")
        .to_owned();
    let underline_color = underline
        .and_then(|ul| hwpx_attr(ul, "color"))
        .and_then(parse_hwpx_color);

    let strikeout = find_child(elem, "strikeout");
    let strikeout_shape = strikeout
        .and_then(|so| hwpx_attr(so, "shape"))
        .unwrap_or("NONE")
        .to_owned();
    let strikeout_color = strikeout
        .and_then(|so| hwpx_attr(so, "color"))
        .and_then(parse_hwpx_color);

    Ok(HwpxCharPr {
        id,
        height_hu,
        text_color,
        shade_color,
        bold: parse_flag_child(elem, &["bold"]),
        italic: parse_flag_child(elem, &["italic"]),
        underline_type,
        underline_color,
        strikeout_shape,
        strikeout_color,
        superscript: parse_flag_child(elem, &["supscript", "superscript"]),
        subscript: parse_flag_child(elem, &["subscript"]),
        font_ref_hangul,
        font_ref_latin,
        spacing_hangul,
        ratio_hangul,
    })
}

fn parse_char_props(
    elem: &RawXmlElement,
    header: &mut HwpxHeader,
    count: &mut usize,
    cancel: &CancellationToken,
) -> Result<(), IoError> {
    for cp_elem in child_elements(elem).filter(|ce| is_hwpx_elem(ce, "charPr")) {
        cancel.check()?;
        bump_resource_count(count)?;
        let cp = parse_one_char_pr(cp_elem)?;
        header.char_props.insert(cp.id, cp);
    }
    Ok(())
}

fn parse_one_tab_pr(elem: &RawXmlElement) -> Result<HwpxTabPr, IoError> {
    let id = require_u32_attr(elem, "id")?;
    let auto_tab_left = parse_bool_attr(elem, "autoTabLeft", false);
    let auto_tab_right = parse_bool_attr(elem, "autoTabRight", false);
    let mut items = Vec::new();
    for item_elem in child_elements(elem).filter(|ce| is_hwpx_elem(ce, "tabItem")) {
        let pos_hu = parse_i64_attr(item_elem, "pos", 0)?;
        let align = hwpx_attr(item_elem, "type")
            .or_else(|| hwpx_attr(item_elem, "align"))
            .unwrap_or("LEFT")
            .to_owned();
        let leader = hwpx_attr(item_elem, "leader").unwrap_or("NONE").to_owned();
        items.push(HwpxTabItem {
            pos_hu,
            align,
            leader,
        });
    }
    Ok(HwpxTabPr {
        id,
        auto_tab_left,
        auto_tab_right,
        items,
    })
}

fn parse_tab_props(
    elem: &RawXmlElement,
    header: &mut HwpxHeader,
    count: &mut usize,
    cancel: &CancellationToken,
) -> Result<(), IoError> {
    for tp_elem in child_elements(elem).filter(|ce| is_hwpx_elem(ce, "tabPr")) {
        cancel.check()?;
        bump_resource_count(count)?;
        let tp = parse_one_tab_pr(tp_elem)?;
        header.tab_props.insert(tp.id, tp);
    }
    Ok(())
}

fn parse_one_numbering(elem: &RawXmlElement) -> Result<HwpxNumbering, IoError> {
    let id = require_u32_attr(elem, "id")?;
    let start = parse_u32_attr(elem, "start", 0)?;
    let mut levels = Vec::new();
    for head_elem in child_elements(elem).filter(|ce| is_hwpx_elem(ce, "paraHead")) {
        levels.push(HwpxNumberingLevel {
            level: parse_u8_attr(head_elem, "level", 1)?,
            start: parse_u32_attr(head_elem, "start", 1)?,
            num_format: hwpx_attr(head_elem, "numFormat")
                .unwrap_or("DIGIT")
                .to_owned(),
            text: elem_text(head_elem),
            align: hwpx_attr(head_elem, "align").unwrap_or("LEFT").to_owned(),
        });
    }
    Ok(HwpxNumbering { id, start, levels })
}

fn parse_numberings(
    elem: &RawXmlElement,
    header: &mut HwpxHeader,
    count: &mut usize,
    cancel: &CancellationToken,
) -> Result<(), IoError> {
    for num_elem in child_elements(elem).filter(|ce| is_hwpx_elem(ce, "numbering")) {
        cancel.check()?;
        bump_resource_count(count)?;
        let num = parse_one_numbering(num_elem)?;
        header.numberings.insert(num.id, num);
    }
    Ok(())
}

fn parse_one_bullet(elem: &RawXmlElement) -> Result<HwpxBullet, IoError> {
    let id = require_u32_attr(elem, "id")?;
    let char_text = hwpx_attr(elem, "char").unwrap_or_default().to_owned();
    let level_text = find_child(elem, "paraHead")
        .map(elem_text)
        .unwrap_or_default();
    Ok(HwpxBullet {
        id,
        char_text,
        level_text,
    })
}

fn parse_bullets(
    elem: &RawXmlElement,
    header: &mut HwpxHeader,
    count: &mut usize,
    cancel: &CancellationToken,
) -> Result<(), IoError> {
    for bul_elem in child_elements(elem).filter(|ce| is_hwpx_elem(ce, "bullet")) {
        cancel.check()?;
        bump_resource_count(count)?;
        let bul = parse_one_bullet(bul_elem)?;
        header.bullets.insert(bul.id, bul);
    }
    Ok(())
}

fn find_switch_child<'a>(
    para_elem: &'a RawXmlElement,
    branch_name: &str,
    target_name: &str,
) -> Option<&'a RawXmlElement> {
    child_elements(para_elem)
        .filter(|ce| is_hwpx_elem(ce, "switch"))
        .flat_map(|sw| child_elements(sw).filter(|br| is_hwpx_elem(br, branch_name)))
        .find_map(|br| find_child(br, target_name))
}

fn resolve_para_child<'a>(
    para_elem: &'a RawXmlElement,
    target_name: &str,
) -> Option<&'a RawXmlElement> {
    find_switch_child(para_elem, "default", target_name)
        .or_else(|| find_child(para_elem, target_name))
        .or_else(|| find_switch_child(para_elem, "case", target_name))
}

fn parse_margin_value(margin_elem: &RawXmlElement, child_name: &str) -> Result<i64, IoError> {
    match find_child(margin_elem, child_name) {
        Some(child) => parse_i64_attr(child, "value", 0),
        None => Ok(0),
    }
}

fn apply_para_margin(margin_elem: &RawXmlElement, pp: &mut HwpxParaPr) -> Result<(), IoError> {
    let indent_elem =
        find_child(margin_elem, "intent").or_else(|| find_child(margin_elem, "indent"));
    pp.indent_hu = match indent_elem {
        Some(el) => parse_i64_attr(el, "value", 0)?,
        None => 0,
    };
    pp.left_margin_hu = parse_margin_value(margin_elem, "left")?;
    pp.right_margin_hu = parse_margin_value(margin_elem, "right")?;
    pp.prev_spacing_hu = parse_margin_value(margin_elem, "prev")?;
    pp.next_spacing_hu = parse_margin_value(margin_elem, "next")?;
    Ok(())
}

fn parse_one_para_pr(elem: &RawXmlElement) -> Result<HwpxParaPr, IoError> {
    let id = require_u32_attr(elem, "id")?;
    let tab_pr_id_ref = parse_u32_attr(elem, "tabPrIDRef", 0)?;
    let align = find_child(elem, "align")
        .and_then(|al| hwpx_attr(al, "horizontal"))
        .unwrap_or("JUSTIFY")
        .to_owned();

    let heading = find_child(elem, "heading");
    let heading_type = heading
        .and_then(|hd| hwpx_attr(hd, "type"))
        .unwrap_or("NONE")
        .to_owned();
    let heading_id_ref = heading
        .map(|hd| parse_u32_attr(hd, "idRef", 0))
        .transpose()?
        .unwrap_or(0);
    let heading_level = heading
        .map(|hd| parse_u8_attr(hd, "level", 0))
        .transpose()?
        .unwrap_or(0);

    let break_setting = find_child(elem, "breakSetting");
    let keep_with_next = break_setting.is_some_and(|bs| parse_bool_attr(bs, "keepWithNext", false));
    let keep_lines = break_setting.is_some_and(|bs| parse_bool_attr(bs, "keepLines", false));
    let page_break_before =
        break_setting.is_some_and(|bs| parse_bool_attr(bs, "pageBreakBefore", false));
    let widow_orphan = break_setting.is_some_and(|bs| parse_bool_attr(bs, "widowOrphan", false));

    let border_fill_id_ref = find_child(elem, "border")
        .map(|br| parse_u32_attr(br, "borderFillIDRef", 0))
        .transpose()?
        .unwrap_or(0);

    let mut pp = HwpxParaPr {
        id,
        align,
        tab_pr_id_ref,
        border_fill_id_ref,
        heading_type,
        heading_id_ref,
        heading_level,
        keep_with_next,
        keep_lines,
        page_break_before,
        widow_orphan,
        ..HwpxParaPr::default()
    };

    if let Some(margin_elem) = resolve_para_child(elem, "margin") {
        apply_para_margin(margin_elem, &mut pp)?;
    }
    if let Some(ls_elem) = resolve_para_child(elem, "lineSpacing") {
        pp.line_spacing_type = hwpx_attr(ls_elem, "type").unwrap_or("PERCENT").to_owned();
        pp.line_spacing_value = parse_i64_attr(ls_elem, "value", 160)?;
    }

    Ok(pp)
}

fn parse_para_props(
    elem: &RawXmlElement,
    header: &mut HwpxHeader,
    count: &mut usize,
    cancel: &CancellationToken,
) -> Result<(), IoError> {
    for pp_elem in child_elements(elem).filter(|ce| is_hwpx_elem(ce, "paraPr")) {
        cancel.check()?;
        bump_resource_count(count)?;
        let pp = parse_one_para_pr(pp_elem)?;
        header.para_props.insert(pp.id, pp);
    }
    Ok(())
}

fn parse_one_style(elem: &RawXmlElement) -> Result<HwpxStyle, IoError> {
    Ok(HwpxStyle {
        id: require_u32_attr(elem, "id")?,
        style_type: hwpx_attr(elem, "type").unwrap_or("PARA").to_owned(),
        name: hwpx_attr(elem, "name").unwrap_or_default().to_owned(),
        eng_name: hwpx_attr(elem, "engName").unwrap_or_default().to_owned(),
        para_pr_id_ref: parse_u32_attr(elem, "paraPrIDRef", 0)?,
        char_pr_id_ref: parse_u32_attr(elem, "charPrIDRef", 0)?,
        next_style_id_ref: parse_u32_attr(elem, "nextStyleIDRef", 0)?,
    })
}

fn parse_styles(
    elem: &RawXmlElement,
    header: &mut HwpxHeader,
    count: &mut usize,
    cancel: &CancellationToken,
) -> Result<(), IoError> {
    for st_elem in child_elements(elem).filter(|ce| is_hwpx_elem(ce, "style")) {
        cancel.check()?;
        bump_resource_count(count)?;
        let st = parse_one_style(st_elem)?;
        header.styles.insert(st.id, st);
    }
    Ok(())
}

fn parse_ref_list(
    ref_list: &RawXmlElement,
    header: &mut HwpxHeader,
    cancel: &CancellationToken,
) -> Result<(), IoError> {
    let mut count = 0usize;
    for child in child_elements(ref_list) {
        cancel.check()?;
        match child.local_name.as_ref() {
            "fontfaces" if is_hwpx_ns(&child.namespace) => {
                parse_fontfaces(child, header, &mut count, cancel)?;
            }
            "borderFills" if is_hwpx_ns(&child.namespace) => {
                parse_border_fills(child, header, &mut count, cancel)?;
            }
            "charProperties" if is_hwpx_ns(&child.namespace) => {
                parse_char_props(child, header, &mut count, cancel)?;
            }
            "tabProperties" if is_hwpx_ns(&child.namespace) => {
                parse_tab_props(child, header, &mut count, cancel)?;
            }
            "numberings" if is_hwpx_ns(&child.namespace) => {
                parse_numberings(child, header, &mut count, cancel)?;
            }
            "bullets" if is_hwpx_ns(&child.namespace) => {
                parse_bullets(child, header, &mut count, cancel)?;
            }
            "paraProperties" if is_hwpx_ns(&child.namespace) => {
                parse_para_props(child, header, &mut count, cancel)?;
            }
            "styles" if is_hwpx_ns(&child.namespace) => {
                parse_styles(child, header, &mut count, cancel)?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// Parses KS X 6101 `Contents/header.xml` bytes into an [`HwpxHeader`].
///
/// # Errors
///
/// Returns [`IoError::Cancelled`] on cancellation, [`IoError::LimitExceeded`] when XML bounds or
/// [`MAX_HWPX_STYLES`](crate::limits::MAX_HWPX_STYLES) are exceeded, [`IoError::Hwpx`] on invalid
/// header XML structure or malformed numeric attributes, or [`IoError::Store`] on XML parse failure.
pub fn parse_hwpx_header(
    xml: &[u8],
    limits: &ResourceLimits,
    cancel: &CancellationToken,
) -> Result<HwpxHeader, IoError> {
    cancel.check()?;
    let root = read_xml_bounded(xml, limits).map_err(map_store_error)?;
    cancel.check()?;

    if !is_hwpx_elem(&root, "head") {
        return Err(IoError::Hwpx(format!(
            "expected `<hh:head>` root element in HWPX header.xml, found `<{}>`",
            root.local_name
        )));
    }

    let mut header = HwpxHeader::default();
    if let Some(ref_list) = find_child(&root, "refList") {
        parse_ref_list(ref_list, &mut header, cancel)?;
    }
    Ok(header)
}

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

fn check_style_budget(total_count: usize) -> Result<(), IoError> {
    if total_count >= MAX_HWPX_STYLES {
        return Err(IoError::LimitExceeded(format!(
            "HWPX header resource count reaches MAX_HWPX_STYLES {MAX_HWPX_STYLES}"
        )));
    }
    Ok(())
}

fn intern_into<T>(
    table: &mut BTreeMap<u32, T>,
    index: &mut HashMap<T, u32>,
    total_count: usize,
    min_id: u32,
    mut spec: T,
) -> Result<u32, IoError>
where
    T: Clone + Eq + Hash + HasHwpxId,
{
    *spec.id_mut() = 0;
    if let Some(&existing_id) = index.get(&spec) {
        return Ok(existing_id);
    }

    check_style_budget(total_count)?;
    let next_id = match table.keys().next_back() {
        Some(&max_id) => max_id
            .max(min_id.saturating_sub(1))
            .checked_add(1)
            .ok_or_else(|| IoError::Hwpx("HWPX header resource ID overflow".to_owned()))?,
        None => min_id,
    };

    index.insert(spec.clone(), next_id);
    *spec.id_mut() = next_id;
    table.insert(next_id, spec);
    Ok(next_id)
}

fn normalize_color_opt(color: &mut Option<String>) {
    *color = color.as_deref().and_then(parse_hwpx_color);
}

fn normalize_border_fill(spec: &mut HwpxBorderFill) {
    normalize_color_opt(&mut spec.left.color);
    normalize_color_opt(&mut spec.right.color);
    normalize_color_opt(&mut spec.top.color);
    normalize_color_opt(&mut spec.bottom.color);
    normalize_color_opt(&mut spec.bg_color);
}

fn normalize_char_pr(spec: &mut HwpxCharPr) {
    normalize_color_opt(&mut spec.text_color);
    normalize_color_opt(&mut spec.shade_color);
    normalize_color_opt(&mut spec.underline_color);
    normalize_color_opt(&mut spec.strikeout_color);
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

fn esc_attr(s: &str) -> Result<Cow<'_, str>, IoError> {
    escape_xml_attr(s).map_err(map_store_error)
}

fn esc_text(s: &str) -> Result<Cow<'_, str>, IoError> {
    escape_xml(s).map_err(map_store_error)
}

fn bool_01(val: bool) -> u8 {
    u8::from(val)
}

fn write_fontfaces_xml(
    xml: &mut String,
    font_faces: &BTreeMap<String, BTreeMap<u32, String>>,
) -> Result<(), IoError> {
    let _ = writeln!(xml, "    <hh:fontfaces itemCnt=\"{}\">", font_faces.len());
    for (lang, fonts) in font_faces {
        let escaped_lang = esc_attr(lang)?;
        let _ = writeln!(
            xml,
            "      <hh:fontface lang=\"{escaped_lang}\" fontCnt=\"{}\">",
            fonts.len()
        );
        for (id, face) in fonts {
            let escaped_face = esc_attr(face)?;
            let _ = writeln!(
                xml,
                "        <hh:font id=\"{id}\" face=\"{escaped_face}\" type=\"TTF\" isEmbedded=\"0\"/>"
            );
        }
        xml.push_str("      </hh:fontface>\n");
    }
    xml.push_str("    </hh:fontfaces>\n");
    Ok(())
}

fn write_border_side_xml(
    xml: &mut String,
    tag: &str,
    side: &HwpxBorderSide,
) -> Result<(), IoError> {
    let line_type = esc_attr(&side.line_type)?;
    let width = esc_attr(&side.width_mm)?;
    let color = format_hwpx_color(side.color.as_deref());
    let _ = writeln!(
        xml,
        "        <hh:{tag} type=\"{line_type}\" width=\"{width}\" color=\"{color}\"/>"
    );
    Ok(())
}

fn write_border_fills_xml(
    xml: &mut String,
    border_fills: &BTreeMap<u32, HwpxBorderFill>,
) -> Result<(), IoError> {
    let _ = writeln!(
        xml,
        "    <hh:borderFills itemCnt=\"{}\">",
        border_fills.len()
    );
    for bf in border_fills.values() {
        let _ = writeln!(
            xml,
            "      <hh:borderFill id=\"{}\" threeD=\"0\" shadow=\"0\" centerLine=\"NONE\" breakCellSeparateLine=\"0\">",
            bf.id
        );
        xml.push_str("        <hh:slash type=\"NONE\" Crooked=\"0\" isCounter=\"0\"/>\n");
        xml.push_str("        <hh:backSlash type=\"NONE\" Crooked=\"0\" isCounter=\"0\"/>\n");
        write_border_side_xml(xml, "leftBorder", &bf.left)?;
        write_border_side_xml(xml, "rightBorder", &bf.right)?;
        write_border_side_xml(xml, "topBorder", &bf.top)?;
        write_border_side_xml(xml, "bottomBorder", &bf.bottom)?;
        xml.push_str("        <hh:diagonal type=\"NONE\" width=\"0.1 mm\" color=\"none\"/>\n");
        if let Some(bg) = bf.bg_color.as_deref() {
            let face_color = format_hwpx_color(Some(bg));
            xml.push_str("        <hc:fillBrush>\n");
            let _ = writeln!(
                xml,
                "          <hc:winBrush faceColor=\"{face_color}\" hatchColor=\"#999999\" alpha=\"0\"/>"
            );
            xml.push_str("        </hc:fillBrush>\n");
        }
        xml.push_str("      </hh:borderFill>\n");
    }
    xml.push_str("    </hh:borderFills>\n");
    Ok(())
}

fn write_char_props_xml(
    xml: &mut String,
    char_props: &BTreeMap<u32, HwpxCharPr>,
) -> Result<(), IoError> {
    let _ = writeln!(
        xml,
        "    <hh:charProperties itemCnt=\"{}\">",
        char_props.len()
    );
    for cp in char_props.values() {
        let text_color = format_hwpx_color(cp.text_color.as_deref());
        let shade_color = format_hwpx_color(cp.shade_color.as_deref());
        let ul_type = esc_attr(&cp.underline_type)?;
        let ul_color = format_hwpx_color(cp.underline_color.as_deref());
        let so_shape = esc_attr(&cp.strikeout_shape)?;
        let so_color = format_hwpx_color(cp.strikeout_color.as_deref());

        let _ = writeln!(
            xml,
            "      <hh:charPr id=\"{}\" height=\"{}\" textColor=\"{text_color}\" shadeColor=\"{shade_color}\" useFontSpace=\"0\" useKerning=\"0\" symMark=\"NONE\" borderFillIDRef=\"2\">",
            cp.id, cp.height_hu
        );
        let _ = writeln!(
            xml,
            "        <hh:fontRef hangul=\"{h}\" latin=\"{l}\" hanja=\"{h}\" japanese=\"{h}\" other=\"{h}\" symbol=\"{l}\" user=\"{h}\"/>",
            h = cp.font_ref_hangul,
            l = cp.font_ref_latin
        );
        let _ = writeln!(
            xml,
            "        <hh:ratio hangul=\"{r}\" latin=\"{r}\" hanja=\"{r}\" japanese=\"{r}\" other=\"{r}\" symbol=\"{r}\" user=\"{r}\"/>",
            r = cp.ratio_hangul
        );
        let _ = writeln!(
            xml,
            "        <hh:spacing hangul=\"{s}\" latin=\"{s}\" hanja=\"{s}\" japanese=\"{s}\" other=\"{s}\" symbol=\"{s}\" user=\"{s}\"/>",
            s = cp.spacing_hangul
        );
        xml.push_str("        <hh:relSz hangul=\"100\" latin=\"100\" hanja=\"100\" japanese=\"100\" other=\"100\" symbol=\"100\" user=\"100\"/>\n");
        xml.push_str("        <hh:offset hangul=\"0\" latin=\"0\" hanja=\"0\" japanese=\"0\" other=\"0\" symbol=\"0\" user=\"0\"/>\n");
        if cp.bold {
            xml.push_str("        <hh:bold/>\n");
        }
        if cp.italic {
            xml.push_str("        <hh:italic/>\n");
        }
        let _ = writeln!(
            xml,
            "        <hh:underline type=\"{ul_type}\" shape=\"SOLID\" color=\"{ul_color}\"/>"
        );
        let _ = writeln!(
            xml,
            "        <hh:strikeout shape=\"{so_shape}\" color=\"{so_color}\"/>"
        );
        if cp.superscript {
            xml.push_str("        <hh:supscript/>\n");
        }
        if cp.subscript {
            xml.push_str("        <hh:subscript/>\n");
        }
        xml.push_str("      </hh:charPr>\n");
    }
    xml.push_str("    </hh:charProperties>\n");
    Ok(())
}

fn write_tab_props_xml(
    xml: &mut String,
    tab_props: &BTreeMap<u32, HwpxTabPr>,
) -> Result<(), IoError> {
    let _ = writeln!(
        xml,
        "    <hh:tabProperties itemCnt=\"{}\">",
        tab_props.len()
    );
    for tp in tab_props.values() {
        let _ = writeln!(
            xml,
            "      <hh:tabPr id=\"{}\" autoTabLeft=\"{}\" autoTabRight=\"{}\">",
            tp.id,
            bool_01(tp.auto_tab_left),
            bool_01(tp.auto_tab_right)
        );
        for item in &tp.items {
            let align = esc_attr(&item.align)?;
            let leader = esc_attr(&item.leader)?;
            let _ = writeln!(
                xml,
                "        <hh:tabItem pos=\"{}\" type=\"{align}\" leader=\"{leader}\" unit=\"HWPUNIT\"/>",
                item.pos_hu
            );
        }
        xml.push_str("      </hh:tabPr>\n");
    }
    xml.push_str("    </hh:tabProperties>\n");
    Ok(())
}

fn write_numberings_xml(
    xml: &mut String,
    numberings: &BTreeMap<u32, HwpxNumbering>,
) -> Result<(), IoError> {
    let _ = writeln!(xml, "    <hh:numberings itemCnt=\"{}\">", numberings.len());
    for num in numberings.values() {
        let _ = writeln!(
            xml,
            "      <hh:numbering id=\"{}\" start=\"{}\">",
            num.id, num.start
        );
        for lvl in &num.levels {
            let align = esc_attr(&lvl.align)?;
            let num_format = esc_attr(&lvl.num_format)?;
            let text = esc_text(&lvl.text)?;
            let _ = writeln!(
                xml,
                "        <hh:paraHead start=\"{}\" level=\"{}\" align=\"{align}\" useInstWidth=\"1\" autoIndent=\"1\" widthAdjust=\"0\" textOffsetType=\"PERCENT\" textOffset=\"50\" numFormat=\"{num_format}\" charPrIDRef=\"4294967295\" checkable=\"0\">{text}</hh:paraHead>",
                lvl.start, lvl.level
            );
        }
        xml.push_str("      </hh:numbering>\n");
    }
    xml.push_str("    </hh:numberings>\n");
    Ok(())
}

fn write_bullets_xml(xml: &mut String, bullets: &BTreeMap<u32, HwpxBullet>) -> Result<(), IoError> {
    let _ = writeln!(xml, "    <hh:bullets itemCnt=\"{}\">", bullets.len());
    for bul in bullets.values() {
        let char_attr = esc_attr(&bul.char_text)?;
        let level_text = esc_text(&bul.level_text)?;
        let _ = writeln!(
            xml,
            "      <hh:bullet id=\"{}\" char=\"{char_attr}\" useImage=\"0\">",
            bul.id
        );
        let _ = writeln!(
            xml,
            "        <hh:paraHead level=\"0\" align=\"LEFT\" useInstWidth=\"0\" autoIndent=\"1\" widthAdjust=\"0\" textOffsetType=\"PERCENT\" textOffset=\"50\" numFormat=\"DIGIT\" charPrIDRef=\"4294967295\" checkable=\"0\">{level_text}</hh:paraHead>"
        );
        xml.push_str("      </hh:bullet>\n");
    }
    xml.push_str("    </hh:bullets>\n");
    Ok(())
}

fn write_para_props_xml(
    xml: &mut String,
    para_props: &BTreeMap<u32, HwpxParaPr>,
) -> Result<(), IoError> {
    let _ = writeln!(
        xml,
        "    <hh:paraProperties itemCnt=\"{}\">",
        para_props.len()
    );
    for pp in para_props.values() {
        let align = esc_attr(&pp.align)?;
        let heading_type = esc_attr(&pp.heading_type)?;
        let ls_type = esc_attr(&pp.line_spacing_type)?;

        let _ = writeln!(
            xml,
            "      <hh:paraPr id=\"{}\" tabPrIDRef=\"{}\" condense=\"0\" fontLineHeight=\"0\" snapToGrid=\"1\" suppressLineNumbers=\"0\" checked=\"0\">",
            pp.id, pp.tab_pr_id_ref
        );
        let _ = writeln!(
            xml,
            "        <hh:align horizontal=\"{align}\" vertical=\"BASELINE\"/>"
        );
        let _ = writeln!(
            xml,
            "        <hh:heading type=\"{heading_type}\" idRef=\"{}\" level=\"{}\"/>",
            pp.heading_id_ref, pp.heading_level
        );
        let _ = writeln!(
            xml,
            "        <hh:breakSetting breakLatinWord=\"KEEP_WORD\" breakNonLatinWord=\"KEEP_WORD\" widowOrphan=\"{}\" keepWithNext=\"{}\" keepLines=\"{}\" pageBreakBefore=\"{}\" lineWrap=\"BREAK\"/>",
            bool_01(pp.widow_orphan),
            bool_01(pp.keep_with_next),
            bool_01(pp.keep_lines),
            bool_01(pp.page_break_before)
        );
        xml.push_str("        <hh:autoSpacing eAsianEng=\"0\" eAsianNum=\"0\"/>\n");
        xml.push_str("        <hp:switch>\n");
        xml.push_str("          <hp:default>\n");
        xml.push_str("            <hh:margin>\n");
        let _ = writeln!(
            xml,
            "              <hc:intent value=\"{}\" unit=\"HWPUNIT\"/>",
            pp.indent_hu
        );
        let _ = writeln!(
            xml,
            "              <hc:left value=\"{}\" unit=\"HWPUNIT\"/>",
            pp.left_margin_hu
        );
        let _ = writeln!(
            xml,
            "              <hc:right value=\"{}\" unit=\"HWPUNIT\"/>",
            pp.right_margin_hu
        );
        let _ = writeln!(
            xml,
            "              <hc:prev value=\"{}\" unit=\"HWPUNIT\"/>",
            pp.prev_spacing_hu
        );
        let _ = writeln!(
            xml,
            "              <hc:next value=\"{}\" unit=\"HWPUNIT\"/>",
            pp.next_spacing_hu
        );
        xml.push_str("            </hh:margin>\n");
        let _ = writeln!(
            xml,
            "            <hh:lineSpacing type=\"{ls_type}\" value=\"{}\" unit=\"HWPUNIT\"/>",
            pp.line_spacing_value
        );
        xml.push_str("          </hp:default>\n");
        xml.push_str("        </hp:switch>\n");
        let _ = writeln!(
            xml,
            "        <hh:border borderFillIDRef=\"{}\" offsetLeft=\"0\" offsetRight=\"0\" offsetTop=\"0\" offsetBottom=\"0\" connect=\"0\" ignoreMargin=\"0\"/>",
            pp.border_fill_id_ref
        );
        xml.push_str("      </hh:paraPr>\n");
    }
    xml.push_str("    </hh:paraProperties>\n");
    Ok(())
}

fn write_styles_xml(xml: &mut String, styles: &BTreeMap<u32, HwpxStyle>) -> Result<(), IoError> {
    let _ = writeln!(xml, "    <hh:styles itemCnt=\"{}\">", styles.len());
    for st in styles.values() {
        let style_type = esc_attr(&st.style_type)?;
        let name = esc_attr(&st.name)?;
        let eng_name = esc_attr(&st.eng_name)?;
        let _ = writeln!(
            xml,
            "      <hh:style id=\"{}\" type=\"{style_type}\" name=\"{name}\" engName=\"{eng_name}\" paraPrIDRef=\"{}\" charPrIDRef=\"{}\" nextStyleIDRef=\"{}\" langID=\"1042\" lockForm=\"0\"/>",
            st.id, st.para_pr_id_ref, st.char_pr_id_ref, st.next_style_id_ref
        );
    }
    xml.push_str("    </hh:styles>\n");
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use rocx_contracts::ResourceLimits;

    use super::{
        HwpxBorderFill, HwpxBorderSide, HwpxBullet, HwpxCharPr, HwpxFontFace, HwpxHeaderBuilder,
        HwpxNumbering, HwpxNumberingLevel, HwpxParaPr, HwpxStyle, HwpxTabItem, HwpxTabPr,
        parse_hwpx_header,
    };
    use crate::limits::MAX_HWPX_STYLES;
    use crate::{CancellationToken, IoError};

    const REALISTIC_KOREAN_HEADER_XML: &str = r##"<?xml version="1.0" encoding="UTF-8"?>
<hh:head xmlns:hh="http://www.hancom.co.kr/hwpml/2011/head"
         xmlns:hc="http://www.hancom.co.kr/hwpml/2011/core"
         xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph"
         version="1.4" secCnt="1">
  <hh:refList>
    <hh:fontfaces itemCnt="2">
      <hh:fontface lang="HANGUL" fontCnt="2">
        <hh:font id="0" face="함초롬돋움" type="TTF" isEmbedded="0"/>
        <hh:font id="1" face="맑은 고딕" type="TTF" isEmbedded="0"/>
      </hh:fontface>
      <hh:fontface lang="LATIN" fontCnt="1">
        <hh:font id="0" face="Calibri" type="TTF" isEmbedded="0"/>
      </hh:fontface>
    </hh:fontfaces>
    <hh:borderFills itemCnt="2">
      <hh:borderFill id="1">
        <hh:leftBorder type="NONE" width="0.1 mm" color="none"/>
        <hh:rightBorder type="NONE" width="0.1 mm" color="none"/>
        <hh:topBorder type="NONE" width="0.1 mm" color="none"/>
        <hh:bottomBorder type="NONE" width="0.1 mm" color="none"/>
      </hh:borderFill>
      <hh:borderFill id="2">
        <hh:leftBorder type="SOLID" width="0.12 mm" color="#1f4e79"/>
        <hh:rightBorder type="SOLID" width="0.12 mm" color="#1f4e79"/>
        <hh:topBorder type="DOUBLE_SLIM" width="0.4 mm" color="#000000"/>
        <hh:bottomBorder type="NONE" width="0.1 mm" color="none"/>
        <hc:fillBrush>
          <hc:winBrush faceColor="#eef3f9" hatchColor="#999999" alpha="0"/>
        </hc:fillBrush>
      </hh:borderFill>
    </hh:borderFills>
    <hh:charProperties itemCnt="2">
      <hh:charPr id="0" height="1000" textColor="#000000" shadeColor="none">
        <hh:fontRef hangul="0" latin="0"/>
        <hh:ratio hangul="100"/>
        <hh:spacing hangul="0"/>
      </hh:charPr>
      <hh:charPr id="1" height="1200" textColor="#1f4e79" shadeColor="#ffff00">
        <hh:fontRef hangul="1" latin="0"/>
        <hh:ratio hangul="95"/>
        <hh:spacing hangul="-5"/>
        <hh:bold/>
        <hh:italic/>
        <hh:underline type="BOTTOM" shape="SOLID" color="#1f4e79"/>
        <hh:strikeout shape="SOLID" color="#ff0000"/>
        <hh:supscript/>
      </hh:charPr>
    </hh:charProperties>
    <hh:tabProperties itemCnt="1">
      <hh:tabPr id="1" autoTabLeft="1" autoTabRight="0">
        <hh:tabItem pos="4000" type="RIGHT" leader="DOT"/>
      </hh:tabPr>
    </hh:tabProperties>
    <hh:numberings itemCnt="1">
      <hh:numbering id="1" start="1">
        <hh:paraHead start="1" level="1" align="LEFT" numFormat="DIGIT">^1.</hh:paraHead>
        <hh:paraHead start="1" level="2" align="LEFT" numFormat="HANGUL_SYLLABLE">^2)</hh:paraHead>
      </hh:numbering>
    </hh:numberings>
    <hh:bullets itemCnt="1">
      <hh:bullet id="1" char="●">
        <hh:paraHead level="0">●</hh:paraHead>
      </hh:bullet>
    </hh:bullets>
    <hh:paraProperties itemCnt="3">
      <hh:paraPr id="0" tabPrIDRef="0">
        <hh:align horizontal="JUSTIFY"/>
        <hh:heading type="NONE" idRef="0" level="0"/>
        <hh:breakSetting widowOrphan="1" keepWithNext="0" keepLines="0" pageBreakBefore="0"/>
        <hp:switch>
          <hp:case hp:required-namespace="http://www.hancom.co.kr/hwpml/2016/HwpUnitChar">
            <hh:margin>
              <hc:intent value="2" unit="CHAR"/>
              <hc:left value="4" unit="CHAR"/>
              <hc:right value="0" unit="CHAR"/>
              <hc:prev value="1" unit="CHAR"/>
              <hc:next value="1" unit="CHAR"/>
            </hh:margin>
            <hh:lineSpacing type="PERCENT" value="130" unit="CHAR"/>
          </hp:case>
          <hp:default>
            <hh:margin>
              <hc:intent value="-200" unit="HWPUNIT"/>
              <hc:left value="400" unit="HWPUNIT"/>
              <hc:right value="100" unit="HWPUNIT"/>
              <hc:prev value="240" unit="HWPUNIT"/>
              <hc:next value="120" unit="HWPUNIT"/>
            </hh:margin>
            <hh:lineSpacing type="PERCENT" value="160" unit="HWPUNIT"/>
          </hp:default>
        </hp:switch>
        <hh:border borderFillIDRef="2"/>
      </hh:paraPr>
      <hh:paraPr id="1" tabPrIDRef="1">
        <hh:align horizontal="CENTER"/>
        <hh:heading type="OUTLINE" idRef="1" level="1"/>
        <hh:breakSetting widowOrphan="0" keepWithNext="1" keepLines="1" pageBreakBefore="1"/>
        <hh:margin>
          <hc:indent value="300" unit="HWPUNIT"/>
          <hc:left value="0" unit="HWPUNIT"/>
          <hc:right value="0" unit="HWPUNIT"/>
          <hc:prev value="600" unit="HWPUNIT"/>
          <hc:next value="300" unit="HWPUNIT"/>
        </hh:margin>
        <hh:lineSpacing type="FIXED" value="1400" unit="HWPUNIT"/>
        <hh:border borderFillIDRef="1"/>
      </hh:paraPr>
      <hh:paraPr id="2" tabPrIDRef="0">
        <hh:align horizontal="LEFT"/>
        <hp:switch>
          <hp:case hp:required-namespace="http://www.hancom.co.kr/hwpml/2016/HwpUnitChar">
            <hh:margin>
              <hc:intent value="150" unit="HWPUNIT"/>
              <hc:left value="250" unit="HWPUNIT"/>
            </hh:margin>
            <hh:lineSpacing type="AT_LEAST" value="1100" unit="HWPUNIT"/>
          </hp:case>
        </hp:switch>
      </hh:paraPr>
    </hh:paraProperties>
    <hh:styles itemCnt="2">
      <hh:style id="0" type="PARA" name="바탕글" engName="Normal" paraPrIDRef="0" charPrIDRef="0" nextStyleIDRef="0"/>
      <hh:style id="1" type="PARA" name="제목 1" engName="Heading 1" paraPrIDRef="1" charPrIDRef="1" nextStyleIDRef="0"/>
    </hh:styles>
  </hh:refList>
</hh:head>"##;

    #[test]
    fn parse_realistic_korean_header_fonts_borders_and_chars() {
        let header = parse_hwpx_header(
            REALISTIC_KOREAN_HEADER_XML.as_bytes(),
            &ResourceLimits::DEFAULT,
            &CancellationToken::new(),
        )
        .expect("parse header");

        assert_eq!(header.font_name("HANGUL", 0), Some("함초롬돋움"));
        assert_eq!(header.font_name("hangul", 1), Some("맑은 고딕"));
        assert_eq!(header.font_name("LATIN", 0), Some("Calibri"));
        assert_eq!(header.font_name("HANGUL", 99), None);

        let bf2 = header.border_fill(2).expect("borderFill 2");
        assert_eq!(bf2.left.line_type, "SOLID");
        assert_eq!(bf2.left.width_mm, "0.12 mm");
        assert_eq!(bf2.left.color.as_deref(), Some("1F4E79"));
        assert_eq!(bf2.top.line_type, "DOUBLE_SLIM");
        assert_eq!(bf2.bottom.color, None);
        assert_eq!(bf2.bg_color.as_deref(), Some("EEF3F9"));

        let cp1 = header.char_pr(1).expect("charPr 1");
        assert_eq!(
            (
                cp1.height_hu,
                cp1.text_color.as_deref(),
                cp1.shade_color.as_deref(),
                cp1.bold,
                cp1.italic,
                cp1.superscript,
                cp1.subscript
            ),
            (
                1200,
                Some("1F4E79"),
                Some("FFFF00"),
                true,
                true,
                true,
                false
            )
        );
        assert_eq!(
            (
                cp1.underline_type.as_str(),
                cp1.underline_color.as_deref(),
                cp1.strikeout_shape.as_str(),
                cp1.strikeout_color.as_deref(),
                cp1.font_ref_hangul,
                cp1.font_ref_latin,
                cp1.spacing_hangul,
                cp1.ratio_hangul
            ),
            (
                "BOTTOM",
                Some("1F4E79"),
                "SOLID",
                Some("FF0000"),
                1,
                0,
                -5,
                95
            )
        );
    }

    #[test]
    fn parse_realistic_korean_header_tabs_lists_paras_and_styles() {
        let header = parse_hwpx_header(
            REALISTIC_KOREAN_HEADER_XML.as_bytes(),
            &ResourceLimits::DEFAULT,
            &CancellationToken::new(),
        )
        .expect("parse header");

        let tp1 = header.tab_pr(1).expect("tabPr 1");
        assert_eq!(
            (tp1.auto_tab_left, tp1.auto_tab_right, tp1.items.len()),
            (true, false, 1)
        );
        assert_eq!(
            (
                tp1.items[0].pos_hu,
                tp1.items[0].align.as_str(),
                tp1.items[0].leader.as_str()
            ),
            (4000, "RIGHT", "DOT")
        );

        let num1 = header.numbering(1).expect("numbering 1");
        assert_eq!(num1.levels.len(), 2);
        assert_eq!(num1.levels[0].text, "^1.");
        assert_eq!(num1.levels[1].num_format, "HANGUL_SYLLABLE");

        let bul1 = header.bullet(1).expect("bullet 1");
        assert_eq!(
            (bul1.char_text.as_str(), bul1.level_text.as_str()),
            ("●", "●")
        );

        // paraPr 0 prefers <hp:default> over <hp:case>
        let pp0 = header.para_pr(0).expect("paraPr 0");
        assert_eq!(
            (
                pp0.align.as_str(),
                pp0.indent_hu,
                pp0.left_margin_hu,
                pp0.right_margin_hu,
                pp0.prev_spacing_hu,
                pp0.next_spacing_hu,
                pp0.line_spacing_type.as_str(),
                pp0.line_spacing_value,
                pp0.border_fill_id_ref,
                pp0.widow_orphan
            ),
            ("JUSTIFY", -200, 400, 100, 240, 120, "PERCENT", 160, 2, true)
        );

        // paraPr 1 reads direct <hh:margin> and <hh:lineSpacing>
        let pp1 = header.para_pr(1).expect("paraPr 1");
        assert_eq!(
            (
                pp1.align.as_str(),
                pp1.indent_hu,
                pp1.prev_spacing_hu,
                pp1.next_spacing_hu,
                pp1.line_spacing_type.as_str(),
                pp1.line_spacing_value,
                pp1.heading_type.as_str(),
                pp1.heading_id_ref,
                pp1.heading_level,
                pp1.keep_with_next,
                pp1.keep_lines,
                pp1.page_break_before
            ),
            (
                "CENTER", 300, 600, 300, "FIXED", 1400, "OUTLINE", 1, 1, true, true, true
            )
        );

        // paraPr 2 falls back to <hp:case> when <hp:default> is absent
        let pp2 = header.para_pr(2).expect("paraPr 2");
        assert_eq!(
            (
                pp2.indent_hu,
                pp2.left_margin_hu,
                pp2.line_spacing_type.as_str(),
                pp2.line_spacing_value
            ),
            (150, 250, "AT_LEAST", 1100)
        );

        let st1 = header.style(1).expect("style 1");
        assert_eq!(
            (
                st1.name.as_str(),
                st1.eng_name.as_str(),
                st1.para_pr_id_ref,
                st1.char_pr_id_ref
            ),
            ("제목 1", "Heading 1", 1, 1)
        );
    }

    #[test]
    fn builder_seeds_required_defaults() {
        let builder = HwpxHeaderBuilder::default();
        let h = builder.header();
        assert_eq!(h.font_name("HANGUL", 0), Some("Malgun Gothic"));
        assert_eq!(h.font_name("LATIN", 0), Some("Calibri"));
        for lang in ["HANJA", "JAPANESE", "OTHER", "SYMBOL", "USER"] {
            assert!(h.font_name(lang, 0).is_some(), "missing default {lang}");
        }
        assert!(h.border_fill(1).is_some());
        assert!(h.border_fill(2).is_some());
        assert!(h.tab_pr(0).is_some());

        let cp0 = h.char_pr(0).expect("default charPr 0");
        assert_eq!(
            (
                cp0.height_hu,
                cp0.text_color.as_deref(),
                cp0.font_ref_hangul
            ),
            (1000, Some("000000"), 0)
        );

        let pp0 = h.para_pr(0).expect("default paraPr 0");
        assert_eq!(
            (
                pp0.align.as_str(),
                pp0.line_spacing_type.as_str(),
                pp0.line_spacing_value,
                pp0.border_fill_id_ref,
                pp0.tab_pr_id_ref
            ),
            ("JUSTIFY", "PERCENT", 160, 2, 0)
        );

        let st0 = h.style(0).expect("default style 0");
        assert_eq!(
            (
                st0.style_type.as_str(),
                st0.name.as_str(),
                st0.eng_name.as_str()
            ),
            ("PARA", "바탕글", "Normal")
        );
    }

    #[test]
    fn builder_deduplicates_and_round_trips_all_tables() {
        let mut builder = HwpxHeaderBuilder::new();

        assert_eq!(
            builder
                .intern_font("HANGUL", "Malgun Gothic")
                .expect("dup font"),
            0
        );
        let f1 = builder
            .intern_font("HANGUL", "Nanum & \"Gothic\" <Pro>")
            .expect("new font");
        assert_eq!(f1, 1);
        assert_eq!(
            builder
                .intern_font("hangul", "Nanum & \"Gothic\" <Pro>")
                .expect("dup font 1"),
            1
        );

        let bf_new = HwpxBorderFill {
            id: 99,
            left: HwpxBorderSide {
                line_type: "SOLID".to_owned(),
                width_mm: "0.2 mm".to_owned(),
                color: Some("#abcdef".to_owned()),
            },
            bg_color: Some("112233".to_owned()),
            ..HwpxBorderFill::default()
        };
        let bf_id = builder
            .intern_border_fill(bf_new.clone())
            .expect("intern borderFill");
        let mut bf_dup = bf_new;
        bf_dup.id = 0;
        bf_dup.left.color = Some("ABCDEF".to_owned());
        assert_eq!(
            (
                bf_id,
                builder.intern_border_fill(bf_dup).expect("dup borderFill")
            ),
            (3, 3)
        );

        let cp_new = HwpxCharPr {
            height_hu: 1400,
            text_color: Some("#334455".to_owned()),
            bold: true,
            underline_type: "BOTTOM".to_owned(),
            underline_color: Some("334455".to_owned()),
            subscript: true,
            font_ref_hangul: f1,
            spacing_hangul: -3,
            ratio_hangul: 98,
            ..HwpxCharPr::default()
        };
        let cp_id = builder
            .intern_char_pr(cp_new.clone())
            .expect("intern charPr");
        assert_eq!(
            (cp_id, builder.intern_char_pr(cp_new).expect("dup charPr")),
            (1, 1)
        );

        let tp_new = HwpxTabPr {
            id: 0,
            auto_tab_left: true,
            auto_tab_right: false,
            items: vec![HwpxTabItem {
                pos_hu: 8000,
                align: "CENTER".to_owned(),
                leader: "DASH".to_owned(),
            }],
        };
        let tp_id = builder.intern_tab_pr(tp_new.clone()).expect("intern tabPr");
        assert_eq!(
            (tp_id, builder.intern_tab_pr(tp_new).expect("dup tabPr")),
            (1, 1)
        );

        let num_new = HwpxNumbering {
            id: 0,
            start: 1,
            levels: vec![HwpxNumberingLevel {
                level: 1,
                start: 1,
                num_format: "DIGIT".to_owned(),
                text: "^1 & <step>".to_owned(),
                align: "LEFT".to_owned(),
            }],
        };
        let num_id = builder
            .intern_numbering(num_new.clone())
            .expect("intern numbering");
        assert_eq!(
            (
                num_id,
                builder.intern_numbering(num_new).expect("dup numbering")
            ),
            (1, 1)
        );

        let bul_new = HwpxBullet {
            id: 0,
            char_text: "◆".to_owned(),
            level_text: "◆".to_owned(),
        };
        let bul_id = builder
            .intern_bullet(bul_new.clone())
            .expect("intern bullet");
        assert_eq!(
            (bul_id, builder.intern_bullet(bul_new).expect("dup bullet")),
            (1, 1)
        );

        let pp_new = HwpxParaPr {
            align: "RIGHT".to_owned(),
            left_margin_hu: 500,
            right_margin_hu: 250,
            indent_hu: -150,
            prev_spacing_hu: 100,
            next_spacing_hu: 200,
            line_spacing_type: "FIXED".to_owned(),
            line_spacing_value: 1500,
            border_fill_id_ref: bf_id,
            tab_pr_id_ref: tp_id,
            heading_type: "NUMBER".to_owned(),
            heading_id_ref: num_id,
            heading_level: 0,
            keep_with_next: true,
            keep_lines: false,
            page_break_before: true,
            widow_orphan: true,
            ..HwpxParaPr::default()
        };
        let pp_id = builder
            .intern_para_pr(pp_new.clone())
            .expect("intern paraPr");
        assert_eq!(
            (pp_id, builder.intern_para_pr(pp_new).expect("dup paraPr")),
            (1, 1)
        );

        let st_new = HwpxStyle {
            id: 0,
            style_type: "PARA".to_owned(),
            name: "강조 \"제목\"".to_owned(),
            eng_name: "Strong <Title>".to_owned(),
            para_pr_id_ref: pp_id,
            char_pr_id_ref: cp_id,
            next_style_id_ref: 0,
        };
        let st_id = builder.intern_style(st_new.clone()).expect("intern style");
        assert_eq!(
            (st_id, builder.intern_style(st_new).expect("dup style")),
            (1, 1)
        );

        let xml_a = builder.to_xml().expect("to_xml");
        let xml_b = builder.to_xml().expect("to_xml deterministic");
        assert_eq!(xml_a, xml_b);
        assert!(xml_a.contains(r#"secCnt="1""#));
        let xml_two = builder
            .to_xml_with_section_count(2)
            .expect("to_xml_with_section_count(2)");
        assert!(xml_two.contains(r#"secCnt="2""#));
        let xml_zero = builder
            .to_xml_with_section_count(0)
            .expect("to_xml_with_section_count(0)");
        assert!(xml_zero.contains(r#"secCnt="1""#));

        let reparsed = parse_hwpx_header(
            xml_a.as_bytes(),
            &ResourceLimits::DEFAULT,
            &CancellationToken::new(),
        )
        .expect("reparse generated header");
        assert_eq!(reparsed, builder.into_header());
    }

    #[test]
    fn enforces_max_hwpx_styles_limit_on_parse_and_build() {
        let mut builder = HwpxHeaderBuilder::new();
        for i in 1..=(MAX_HWPX_STYLES + 5) {
            let res = builder.intern_char_pr(HwpxCharPr {
                height_hu: 1000 + i64::try_from(i).expect("fits i64"),
                ..HwpxCharPr::default()
            });
            if res.is_err() {
                assert!(matches!(res, Err(IoError::LimitExceeded(_))));
                break;
            }
            assert!(i < MAX_HWPX_STYLES);
        }
        // Further distinct font intern must also fail once MAX_HWPX_STYLES is reached.
        let font_err = builder
            .intern_font("HANGUL", "OverflowFont")
            .expect_err("font intern must fail at MAX_HWPX_STYLES");
        assert!(matches!(font_err, IoError::LimitExceeded(_)));

        let mut xml = String::from(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<hh:head xmlns:hh="http://www.hancom.co.kr/hwpml/2011/head">
  <hh:refList>
    <hh:charProperties>"#,
        );
        for i in 0..=MAX_HWPX_STYLES {
            let _ = write!(xml, "<hh:charPr id=\"{i}\" height=\"1000\"/>");
        }
        xml.push_str("</hh:charProperties></hh:refList></hh:head>");

        let err = parse_hwpx_header(
            xml.as_bytes(),
            &ResourceLimits::DEFAULT,
            &CancellationToken::new(),
        )
        .expect_err("must reject exceeding MAX_HWPX_STYLES");
        assert!(matches!(err, IoError::LimitExceeded(_)));
    }

    #[test]
    fn rejects_cancelled_non_head_malformed_numbers_and_invalid_font_args() {
        let cancel = CancellationToken::new();
        cancel.cancel();
        let err = parse_hwpx_header(b"<hh:head/>", &ResourceLimits::DEFAULT, &cancel)
            .expect_err("cancelled");
        assert!(matches!(err, IoError::Cancelled));

        let active = CancellationToken::new();
        let empty = parse_hwpx_header(
            br#"<hh:head xmlns:hh="http://www.hancom.co.kr/hwpml/2011/head"/>"#,
            &ResourceLimits::DEFAULT,
            &active,
        )
        .expect("empty head without refList");
        assert!(empty.char_props.is_empty());

        let bad_root = parse_hwpx_header(
            br#"<hs:sec xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section"/>"#,
            &ResourceLimits::DEFAULT,
            &active,
        )
        .expect_err("wrong root");
        assert!(matches!(bad_root, IoError::Hwpx(_)));

        let bad_xml = parse_hwpx_header(b"<hs:sec/>", &ResourceLimits::DEFAULT, &active)
            .expect_err("unbound XML prefix");
        assert!(matches!(bad_xml, IoError::Store(_)));

        let bad_num = parse_hwpx_header(
            br#"<hh:head xmlns:hh="http://www.hancom.co.kr/hwpml/2011/head"><hh:refList><hh:charProperties><hh:charPr id="abc" height="1000"/></hh:charProperties></hh:refList></hh:head>"#,
            &ResourceLimits::DEFAULT,
            &active,
        )
        .expect_err("bad integer");
        assert!(matches!(bad_num, IoError::Hwpx(_)));

        let missing_id = parse_hwpx_header(
            br#"<hh:head xmlns:hh="http://www.hancom.co.kr/hwpml/2011/head"><hh:refList><hh:styles><hh:style name="Normal"/></hh:styles></hh:refList></hh:head>"#,
            &ResourceLimits::DEFAULT,
            &active,
        )
        .expect_err("missing id");
        assert!(matches!(missing_id, IoError::Hwpx(_)));

        let mut builder = HwpxHeaderBuilder::new();
        assert!(matches!(
            builder.intern_font(" ", "Arial"),
            Err(IoError::InvalidInput(_))
        ));
        assert!(matches!(
            builder.intern_font("LATIN", " "),
            Err(IoError::InvalidInput(_))
        ));

        let ff = HwpxFontFace {
            id: 0,
            lang: "HANGUL".to_owned(),
            face: "Malgun Gothic".to_owned(),
        };
        assert_eq!(ff.face, "Malgun Gothic");
    }
}
