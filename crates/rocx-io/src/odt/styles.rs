//! OpenDocument Text (`.odt`) style parsing, inheritance resolution, and OOXML `styles.xml` /
//! `numbering.xml` serialization.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use rocx_contracts::{
    DropCapSpec, HyphenationSettings, ImportWarning, ImportWarningKind, LineNumberingSpec,
};
use rocx_store::{
    MAX_STYLE_CHAIN_DEPTH, RawXmlAttr, RawXmlElement, RawXmlNode, WML_NS, escape_xml_attr,
    is_valid_xml_text, is_xml_ncname,
};

use crate::IoError;
use crate::limits::MAX_ODT_STYLES;
use crate::odt::package::{
    ODF_DRAW_NS, ODF_FO_NS, ODF_LOEXT_NS, ODF_OFFICE_NS, ODF_STYLE_NS, ODF_SVG_NS, ODF_TEXT_NS,
};
use crate::odt::units::{
    OdfColor, OdfUnderlineSpec, OoxmlBorderSpec, odf_align_to_ooxml, odf_color_to_ooxml,
    odf_num_format_to_ooxml, odf_opacity_to_ooxml_alpha_mod, odf_underline_to_ooxml,
    ooxml_underline_to_odf, parse_color_token, parse_odf_border, parse_odf_length,
    parse_odf_length_emu, parse_odf_length_half_points, parse_odf_length_pt,
    parse_odf_length_twips, resolve_odf_length_half_points, rgb_hex_to_ooxml_highlight,
};

const DEFAULT_FONT_SIZE_HP: u32 = 24;
const DEFAULT_PAGE_WIDTH_TWIPS: i32 = 12_240;
const DEFAULT_PAGE_HEIGHT_TWIPS: i32 = 15_840;
const DEFAULT_PAGE_MARGIN_TWIPS: i32 = 1_440;
const DEFAULT_HF_DIST_TWIPS: i32 = 720;
const MAX_STYLE_ID_BYTES: usize = 96;
const MAX_LIST_LEVELS_OOXML: u8 = 8;

/// Built-in OOXML character styles emitted right after the headings, with the fallback
/// definition used when the ODF document does not define them.
const BUILTIN_CHARACTER_STYLES: [(&str, &str); 3] = [
    (
        "Hyperlink",
        r#"<w:style w:type="character" w:styleId="Hyperlink"><w:name w:val="Hyperlink"/><w:basedOn w:val="DefaultParagraphFont"/><w:rPr><w:color w:val="0563C1"/><w:u w:val="single"/></w:rPr></w:style>"#,
    ),
    (
        "FootnoteReference",
        r#"<w:style w:type="character" w:styleId="FootnoteReference"><w:name w:val="footnote reference"/><w:basedOn w:val="DefaultParagraphFont"/><w:rPr><w:vertAlign w:val="superscript"/></w:rPr></w:style>"#,
    ),
    (
        "EndnoteReference",
        r#"<w:style w:type="character" w:styleId="EndnoteReference"><w:name w:val="endnote reference"/><w:basedOn w:val="DefaultParagraphFont"/><w:rPr><w:vertAlign w:val="superscript"/></w:rPr></w:style>"#,
    ),
];

/// Origin scope for automatic styles in an ODT package (`content.xml` vs `styles.xml`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum OdtStyleScope {
    /// Body/notes/annotations inside `content.xml`.
    Content,
    /// Master-page headers and footers inside `styles.xml`.
    MasterHeaderFooter,
}

/// ODF style family (`style:family`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum OdtStyleFamily {
    /// Paragraph style (`"paragraph"`).
    Paragraph,
    /// Character/text style (`"text"`).
    Text,
    /// Table style (`"table"`).
    Table,
    /// Table column style (`"table-column"`).
    TableColumn,
    /// Table row style (`"table-row"`).
    TableRow,
    /// Table cell style (`"table-cell"`).
    TableCell,
    /// Graphic/frame style (`"graphic"`).
    Graphic,
}

impl OdtStyleFamily {
    fn from_odf(raw: &str) -> Option<Self> {
        match raw.trim() {
            "paragraph" => Some(Self::Paragraph),
            "text" => Some(Self::Text),
            "table" => Some(Self::Table),
            "table-column" => Some(Self::TableColumn),
            "table-row" => Some(Self::TableRow),
            "table-cell" => Some(Self::TableCell),
            "graphic" => Some(Self::Graphic),
            _ => None,
        }
    }
}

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

    fn merge_fonts_and_sizes(&mut self, overlay: &Self, fallback_base_hp: u32) {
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

    fn merge_toggles_and_decor(&mut self, overlay: &Self) {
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

/// Paragraph line spacing mode mapped from `fo:line-height` / `style:line-height-at-least` /
/// `style:line-spacing`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OdtLineSpacing {
    /// Proportional line spacing (`240` = single line, `w:lineRule="auto"`).
    Auto(u32),
    /// Exact line height in twips (`w:lineRule="exact"`).
    ExactTwips(i32),
    /// Minimum line height in twips (`w:lineRule="atLeast"`).
    AtLeastTwips(i32),
}

/// Parsed `<style:tab-stop>` specification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OdtTabStop {
    /// Tab position in twips.
    pub pos_twips: i32,
    /// OOXML `ST_TabJc` alignment (`"left"`, `"center"`, `"right"`, `"decimal"`).
    pub align: &'static str,
    /// Optional OOXML `ST_TabTlc` leader (`"dot"`, `"hyphen"`, `"underscore"`, `"none"`).
    pub leader: Option<&'static str>,
}

/// Four-edge box border specification and optional inner padding (`fo:padding*`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OdtBorders {
    /// Top border.
    pub top: Option<OoxmlBorderSpec>,
    /// Left border.
    pub left: Option<OoxmlBorderSpec>,
    /// Bottom border.
    pub bottom: Option<OoxmlBorderSpec>,
    /// Right border.
    pub right: Option<OoxmlBorderSpec>,
    /// Top padding in points.
    pub space_top_pt: Option<u32>,
    /// Left padding in points.
    pub space_left_pt: Option<u32>,
    /// Bottom padding in points.
    pub space_bottom_pt: Option<u32>,
    /// Right padding in points.
    pub space_right_pt: Option<u32>,
}

impl OdtBorders {
    /// Returns `true` when any border edge is present and not `"none"`.
    #[must_use]
    pub fn has_visible_border(&self) -> bool {
        [&self.top, &self.left, &self.bottom, &self.right]
            .into_iter()
            .any(|edge| edge.as_ref().is_some_and(|b| b.val != "none"))
    }

    /// Returns `true` when any border edge or padding is specified.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.top.is_none()
            && self.left.is_none()
            && self.bottom.is_none()
            && self.right.is_none()
            && self.space_top_pt.is_none()
            && self.space_left_pt.is_none()
            && self.space_bottom_pt.is_none()
            && self.space_right_pt.is_none()
    }

    /// Applies `overlay` edges/padding onto `self`.
    pub fn merge_from(&mut self, overlay: &Self) {
        if let Some(v) = &overlay.top {
            self.top = Some(v.clone());
        }
        if let Some(v) = &overlay.left {
            self.left = Some(v.clone());
        }
        if let Some(v) = &overlay.bottom {
            self.bottom = Some(v.clone());
        }
        if let Some(v) = &overlay.right {
            self.right = Some(v.clone());
        }
        if let Some(v) = overlay.space_top_pt {
            self.space_top_pt = Some(v);
        }
        if let Some(v) = overlay.space_left_pt {
            self.space_left_pt = Some(v);
        }
        if let Some(v) = overlay.space_bottom_pt {
            self.space_bottom_pt = Some(v);
        }
        if let Some(v) = overlay.space_right_pt {
            self.space_right_pt = Some(v);
        }
    }
}

/// Drop cap placement mode mapped from `<style:drop-cap>` / `<w:framePr w:dropCap="...">`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OdtDropCapMode {
    /// Dropped within paragraph text lines (`w:dropCap="drop"`).
    #[default]
    Dropped,
    /// Placed in the left/start margin (`w:dropCap="margin"`).
    InMargin,
}

/// Drop cap formatting parsed from `<style:drop-cap>` inside `<style:paragraph-properties>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OdtDropCap {
    /// Drop cap placement mode.
    pub mode: OdtDropCapMode,
    /// Number of vertical body lines spanned (`1..=10`).
    pub lines: u8,
    /// Number of leading characters included (`1..=10`).
    pub char_count: u8,
    /// `true` when ODF specified `style:length="word"`.
    pub whole_word: bool,
    /// Horizontal gap between drop cap and body text in twips (`0..=1440`).
    pub distance_twips: i32,
    /// Optional ODF text style name (`style:style-name`).
    pub style_name: Option<String>,
    /// Resolved font family override, if any.
    pub font_family: Option<String>,
}

impl Default for OdtDropCap {
    fn default() -> Self {
        Self {
            mode: OdtDropCapMode::Dropped,
            lines: DropCapSpec::DEFAULT_LINES,
            char_count: DropCapSpec::MIN_CHARS,
            whole_word: false,
            distance_twips: 0,
            style_name: None,
            font_family: None,
        }
    }
}

/// Document-level line numbering parsed from `<text:linenumbering-configuration>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OdtLineNumbering {
    /// Line increment at which numbers are displayed (`1..=100`).
    pub count_by: u16,
    /// Optional distance from text to line numbers in twips (`0..=14_400`).
    pub distance_twips: Option<i32>,
    /// `true` when numbering restarts per page (`text:restart-on-page="true"`).
    pub restart_on_page: bool,
}

/// Automatic hyphenation attributes parsed from `fo:hyphenate*` properties.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OdtHyphenationProps {
    /// Paragraph/default automatic hyphenation toggle (`fo:hyphenate`).
    pub hyphenate: Option<bool>,
    /// Minimum leading characters before hyphen (`fo:hyphenation-remain-char-count`).
    pub remain_char_count: Option<u8>,
    /// Minimum trailing characters after hyphen (`fo:hyphenation-push-char-count`).
    pub push_char_count: Option<u8>,
    /// Max consecutive hyphenated lines (`0` = no-limit, `1..=50`, `fo:hyphenation-ladder-count`).
    pub ladder_count: Option<u16>,
}

impl OdtHyphenationProps {
    fn merge_from(&mut self, overlay: &Self) {
        if let Some(v) = overlay.hyphenate {
            self.hyphenate = Some(v);
        }
        if let Some(v) = overlay.remain_char_count {
            self.remain_char_count = Some(v);
        }
        if let Some(v) = overlay.push_char_count {
            self.push_char_count = Some(v);
        }
        if let Some(v) = overlay.ladder_count {
            self.ladder_count = Some(v);
        }
    }
}

/// Paragraph properties parsed from `<style:paragraph-properties>`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OdtParaProps {
    /// Horizontal justification (`"left"`, `"center"`, `"right"`, `"both"`).
    pub align: Option<&'static str>,
    /// Line spacing rule and value.
    pub line_spacing: Option<OdtLineSpacing>,
    /// Space before paragraph in twips.
    pub space_before_twips: Option<i32>,
    /// Space after paragraph in twips.
    pub space_after_twips: Option<i32>,
    /// Left indent in twips.
    pub indent_left_twips: Option<i32>,
    /// Right indent in twips.
    pub indent_right_twips: Option<i32>,
    /// First-line indent in twips (negative indicates hanging indent).
    pub first_line_twips: Option<i32>,
    /// Tab stops (`<style:tab-stops>`).
    pub tab_stops: Option<Vec<OdtTabStop>>,
    /// Paragraph borders.
    pub borders: OdtBorders,
    /// Paragraph shading fill (`"RRGGBB"` or `"nil"`).
    pub shading_hex: Option<String>,
    /// Keep with next paragraph (`fo:keep-with-next`).
    pub keep_next: Option<bool>,
    /// Keep lines together (`fo:keep-together`).
    pub keep_lines: Option<bool>,
    /// Page break before (`fo:break-before="page"`).
    pub break_before_page: Option<bool>,
    /// Page break after (`fo:break-after="page"`).
    pub break_after_page: Option<bool>,
    /// Widow/orphan control (`fo:widows`).
    pub widows: Option<bool>,
    /// Orphan control (`fo:orphans`).
    pub orphans: Option<bool>,
    /// Right-to-left paragraph direction (`style:writing-mode="rl-tb"`/`"rl"`).
    pub bidi_rtl: Option<bool>,
    /// Zero-based outline level (`0..=8`).
    pub outline_lvl: Option<u8>,
    /// Explicit starting page number (`style:page-number`).
    pub page_number_start: Option<u32>,
    /// Default tab-stop interval in twips (`style:tab-stop-distance`).
    pub default_tab_stop_twips: Option<i32>,
    /// Drop cap specification (`<style:drop-cap>`).
    pub drop_cap: Option<OdtDropCap>,
    /// Suppress line numbers (`text:number-lines="false"` -> `<w:suppressLineNumbers/>`).
    pub suppress_line_numbers: Option<bool>,
    /// Automatic hyphenation toggle (`fo:hyphenate`).
    pub hyphenate: Option<bool>,
    /// Minimum leading characters before hyphen (`fo:hyphenation-remain-char-count`).
    pub hyphenation_remain_char_count: Option<u8>,
    /// Minimum trailing characters after hyphen (`fo:hyphenation-push-char-count`).
    pub hyphenation_push_char_count: Option<u8>,
    /// Max consecutive hyphenated lines (`fo:hyphenation-ladder-count`).
    pub hyphenation_ladder_count: Option<u16>,
}

impl OdtParaProps {
    /// Returns `true` when no paragraph property is set.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    /// Merges `overlay` onto `self`.
    pub fn merge_from(&mut self, overlay: &Self) {
        self.merge_spacing_and_indent(overlay);
        self.borders.merge_from(&overlay.borders);
        self.merge_layout_toggles(overlay);
        self.merge_drop_cap_and_hyphenation(overlay);
    }

    fn merge_spacing_and_indent(&mut self, overlay: &Self) {
        macro_rules! take_opt {
            ($field:ident) => {
                if let Some(v) = &overlay.$field {
                    self.$field = Some(v.clone());
                }
            };
        }
        take_opt!(align);
        take_opt!(line_spacing);
        take_opt!(space_before_twips);
        take_opt!(space_after_twips);
        take_opt!(indent_left_twips);
        take_opt!(indent_right_twips);
        take_opt!(first_line_twips);
        take_opt!(tab_stops);
        take_opt!(default_tab_stop_twips);
    }

    fn merge_layout_toggles(&mut self, overlay: &Self) {
        macro_rules! take_opt {
            ($field:ident) => {
                if let Some(v) = &overlay.$field {
                    self.$field = Some(v.clone());
                }
            };
        }
        take_opt!(shading_hex);
        take_opt!(keep_next);
        take_opt!(keep_lines);
        take_opt!(break_before_page);
        take_opt!(break_after_page);
        take_opt!(widows);
        take_opt!(orphans);
        take_opt!(bidi_rtl);
        take_opt!(outline_lvl);
        take_opt!(page_number_start);
    }

    fn merge_drop_cap_and_hyphenation(&mut self, overlay: &Self) {
        if let Some(v) = &overlay.drop_cap {
            self.drop_cap = Some(v.clone());
        }
        if let Some(v) = overlay.suppress_line_numbers {
            self.suppress_line_numbers = Some(v);
        }
        if let Some(v) = overlay.hyphenate {
            self.hyphenate = Some(v);
        }
        if let Some(v) = overlay.hyphenation_remain_char_count {
            self.hyphenation_remain_char_count = Some(v);
        }
        if let Some(v) = overlay.hyphenation_push_char_count {
            self.hyphenation_push_char_count = Some(v);
        }
        if let Some(v) = overlay.hyphenation_ladder_count {
            self.hyphenation_ladder_count = Some(v);
        }
    }

    fn apply_hyphenation(&mut self, hyph: &OdtHyphenationProps) {
        if let Some(v) = hyph.hyphenate {
            self.hyphenate = Some(v);
        }
        if let Some(v) = hyph.remain_char_count {
            self.hyphenation_remain_char_count = Some(v);
        }
        if let Some(v) = hyph.push_char_count {
            self.hyphenation_push_char_count = Some(v);
        }
        if let Some(v) = hyph.ladder_count {
            self.hyphenation_ladder_count = Some(v);
        }
    }
}

/// Table properties parsed from `<style:table-properties>`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OdtTableProps {
    /// Absolute table width in twips (`style:width`).
    pub width_twips: Option<i32>,
    /// Relative table width in OOXML 50ths of a percent (`style:rel-width`).
    pub rel_width_pct_50: Option<u32>,
    /// Horizontal table alignment (`"left"`, `"center"`, `"right"`).
    pub align: Option<&'static str>,
    /// Left indent in twips (`fo:margin-left`).
    pub margin_left_twips: Option<i32>,
    /// Table borders (`fo:border*`).
    pub borders: OdtBorders,
    /// Table shading (`fo:background-color`).
    pub shading_hex: Option<String>,
    /// Page break before table (`fo:break-before="page"`).
    pub break_before_page: Option<bool>,
    /// Page break after table (`fo:break-after="page"`).
    pub break_after_page: Option<bool>,
}

impl OdtTableProps {
    fn merge_from(&mut self, overlay: &Self) {
        if let Some(v) = overlay.width_twips {
            self.width_twips = Some(v);
        }
        if let Some(v) = overlay.rel_width_pct_50 {
            self.rel_width_pct_50 = Some(v);
        }
        if let Some(v) = overlay.align {
            self.align = Some(v);
        }
        if let Some(v) = overlay.margin_left_twips {
            self.margin_left_twips = Some(v);
        }
        self.borders.merge_from(&overlay.borders);
        if let Some(v) = &overlay.shading_hex {
            self.shading_hex = Some(v.clone());
        }
        if let Some(v) = overlay.break_before_page {
            self.break_before_page = Some(v);
        }
        if let Some(v) = overlay.break_after_page {
            self.break_after_page = Some(v);
        }
    }
}

/// Table column properties parsed from `<style:table-column-properties>`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OdtTableColProps {
    /// Absolute column width in twips (`style:column-width`).
    pub width_twips: Option<i32>,
    /// Relative column width weight (`style:rel-column-width`).
    pub rel_width: Option<f64>,
}

impl OdtTableColProps {
    fn merge_from(&mut self, overlay: &Self) {
        if let Some(v) = overlay.width_twips {
            self.width_twips = Some(v);
        }
        if let Some(v) = overlay.rel_width {
            self.rel_width = Some(v);
        }
    }
}

/// Table row properties parsed from `<style:table-row-properties>`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OdtTableRowProps {
    /// Row height in twips (`style:row-height` or `style:min-row-height`).
    pub height_twips: Option<i32>,
    /// `true` when `style:row-height` specifies an exact height; `false` for minimum height.
    pub height_is_exact: bool,
    /// Prevent row splitting across pages (`fo:keep-together="always"`).
    pub cant_split: Option<bool>,
    /// Row background fill (`fo:background-color`).
    pub shading_hex: Option<String>,
}

impl OdtTableRowProps {
    /// Returns `true` when the row carries a non-transparent background fill.
    #[must_use]
    pub fn has_visible_shading(&self) -> bool {
        self.shading_hex
            .as_deref()
            .is_some_and(|hex| hex != "nil" && hex != "auto")
    }

    fn merge_from(&mut self, overlay: &Self) {
        if let Some(v) = overlay.height_twips {
            self.height_twips = Some(v);
            self.height_is_exact = overlay.height_is_exact;
        }
        if let Some(v) = overlay.cant_split {
            self.cant_split = Some(v);
        }
        if let Some(v) = &overlay.shading_hex {
            self.shading_hex = Some(v.clone());
        }
    }
}

/// Table cell properties parsed from `<style:table-cell-properties>`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OdtTableCellProps {
    /// Cell borders.
    pub borders: OdtBorders,
    /// Top cell padding in twips.
    pub pad_top_twips: Option<i32>,
    /// Right cell padding in twips.
    pub pad_right_twips: Option<i32>,
    /// Bottom cell padding in twips.
    pub pad_bottom_twips: Option<i32>,
    /// Left cell padding in twips.
    pub pad_left_twips: Option<i32>,
    /// Cell background fill (`"RRGGBB"` or `"nil"`).
    pub shading_hex: Option<String>,
    /// Vertical alignment (`"top"`, `"center"`, `"bottom"`).
    pub v_align: Option<&'static str>,
    /// Cell text direction (`"tbRl"` or `"btLr"`).
    pub text_direction: Option<&'static str>,
}

impl OdtTableCellProps {
    /// Returns `true` when this cell style has non-default borders or shading.
    #[must_use]
    pub fn has_visible_borders_or_shading(&self) -> bool {
        self.borders.has_visible_border()
            || self
                .shading_hex
                .as_deref()
                .is_some_and(|hex| hex != "nil" && hex != "auto")
    }

    fn merge_from(&mut self, overlay: &Self) {
        self.borders.merge_from(&overlay.borders);
        if let Some(v) = overlay.pad_top_twips {
            self.pad_top_twips = Some(v);
        }
        if let Some(v) = overlay.pad_right_twips {
            self.pad_right_twips = Some(v);
        }
        if let Some(v) = overlay.pad_bottom_twips {
            self.pad_bottom_twips = Some(v);
        }
        if let Some(v) = overlay.pad_left_twips {
            self.pad_left_twips = Some(v);
        }
        if let Some(v) = &overlay.shading_hex {
            self.shading_hex = Some(v.clone());
        }
        if let Some(v) = overlay.v_align {
            self.v_align = Some(v);
        }
        if let Some(td) = overlay.text_direction {
            self.text_direction = Some(td);
        }
    }
}

/// Floating text-wrap mode parsed from `<style:graphic-properties>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OdtGraphicWrap {
    /// `<wp:wrapSquare wrapText="..."/>` (default for floating frames).
    #[default]
    SquareBothSides,
    /// `<wp:wrapSquare wrapText="left"/>`.
    SquareLeft,
    /// `<wp:wrapSquare wrapText="right"/>`.
    SquareRight,
    /// `<wp:wrapSquare wrapText="largest"/>`.
    SquareLargest,
    /// `<wp:wrapTopAndBottom/>` (`style:wrap="none"`).
    TopAndBottom,
    /// `<wp:wrapNone/>` (`style:wrap="run-through"`).
    None,
}

/// Graphic/frame properties parsed from `<style:graphic-properties>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OdtGraphicProps {
    /// Text-wrap behavior for anchored drawings.
    pub wrap: OdtGraphicWrap,
    /// `true` when `style:run-through="background"`.
    pub behind_doc: bool,
    /// Horizontal keyword alignment (`"left"`, `"center"`, `"right"`, `"inside"`, `"outside"`).
    pub horiz_pos: Option<&'static str>,
    /// OOXML `wp:positionH/@relativeFrom`.
    pub horiz_rel: &'static str,
    /// Vertical keyword alignment (`"top"`, `"center"`, `"bottom"`).
    pub vert_pos: Option<&'static str>,
    /// OOXML `wp:positionV/@relativeFrom`.
    pub vert_rel: &'static str,
    /// Top distance from text in EMU.
    pub dist_top_emu: u32,
    /// Bottom distance from text in EMU.
    pub dist_bottom_emu: u32,
    /// Left distance from text in EMU.
    pub dist_left_emu: u32,
    /// Right distance from text in EMU.
    pub dist_right_emu: u32,
    /// Raw `fo:clip` value if present.
    pub clip: Option<String>,
    /// Alpha modulation percentage in `0..=100_000` (`draw:image-opacity`).
    pub opacity_amt: Option<i32>,
}

impl Default for OdtGraphicProps {
    fn default() -> Self {
        Self {
            wrap: OdtGraphicWrap::SquareBothSides,
            behind_doc: false,
            horiz_pos: None,
            horiz_rel: "column",
            vert_pos: None,
            vert_rel: "paragraph",
            dist_top_emu: 0,
            dist_bottom_emu: 0,
            dist_left_emu: 0,
            dist_right_emu: 0,
            clip: None,
            opacity_amt: None,
        }
    }
}

impl OdtGraphicProps {
    fn merge_from(&mut self, overlay: &Self, explicit: &GraphicSetFlags) {
        if explicit.wrap {
            self.wrap = overlay.wrap;
        }
        if explicit.behind_doc {
            self.behind_doc = overlay.behind_doc;
        }
        if overlay.horiz_pos.is_some() {
            self.horiz_pos = overlay.horiz_pos;
        }
        if explicit.horiz_rel {
            self.horiz_rel = overlay.horiz_rel;
        }
        if overlay.vert_pos.is_some() {
            self.vert_pos = overlay.vert_pos;
        }
        if explicit.vert_rel {
            self.vert_rel = overlay.vert_rel;
        }
        if explicit.dist_top {
            self.dist_top_emu = overlay.dist_top_emu;
        }
        if explicit.dist_bottom {
            self.dist_bottom_emu = overlay.dist_bottom_emu;
        }
        if explicit.dist_left {
            self.dist_left_emu = overlay.dist_left_emu;
        }
        if explicit.dist_right {
            self.dist_right_emu = overlay.dist_right_emu;
        }
        if let Some(c) = &overlay.clip {
            self.clip = Some(c.clone());
        }
        if let Some(op) = overlay.opacity_amt {
            self.opacity_amt = Some(op);
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct GraphicSetFlags {
    wrap: bool,
    behind_doc: bool,
    horiz_rel: bool,
    vert_rel: bool,
    dist_top: bool,
    dist_bottom: bool,
    dist_left: bool,
    dist_right: bool,
}

/// One level inside an ODF `<text:list-style>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OdtListLevel {
    /// Zero-based OOXML level (`0..=8`, mapped from ODF 1-based `text:level`).
    pub level: u8,
    /// OOXML `ST_NumberFormat` value (`"decimal"`, `"bullet"`, `"lowerRoman"`, etc.).
    pub num_fmt: &'static str,
    /// Prefix before number (`style:num-prefix`).
    pub prefix: String,
    /// Suffix after number (`style:num-suffix`).
    pub suffix: String,
    /// Starting value (`text:start-value`, `>= 1`).
    pub start_value: u32,
    /// Bullet character (`text:bullet-char`).
    pub bullet_char: String,
    /// Number of ancestor levels displayed (`text:display-levels`, `1..=9`).
    pub display_levels: u8,
    /// Left paragraph indent in twips.
    pub indent_left_twips: i32,
    /// Hanging indent in twips.
    pub hanging_twips: i32,
    /// Separator after marker (`"tab"`, `"space"`, `"nothing"`).
    pub suff: &'static str,
    /// Optional run properties for the marker.
    pub text_props: Option<OdtTextProps>,
}

impl Default for OdtListLevel {
    fn default() -> Self {
        Self {
            level: 0,
            num_fmt: "decimal",
            prefix: String::new(),
            suffix: ".".to_owned(),
            start_value: 1,
            bullet_char: "\u{2022}".to_owned(),
            display_levels: 1,
            indent_left_twips: 720,
            hanging_twips: 360,
            suff: "tab",
            text_props: None,
        }
    }
}

/// Parsed `<text:list-style>` definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OdtListStyle {
    /// Style name (`style:name`).
    pub name: String,
    /// Allocated OOXML `abstractNumId` (`>= 3`).
    pub abstract_num_id: u32,
    /// Levels keyed by 0-based `ilvl` (`0..=8`).
    pub levels: BTreeMap<u8, OdtListLevel>,
}

/// Concrete `<w:num>` instance referencing an `abstractNumId`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OoxmlNumInstance {
    /// Concrete `w:num/@w:numId`.
    pub num_id: u32,
    /// Target `w:abstractNumId/@w:val`.
    pub abstract_num_id: u32,
    /// Optional `(ilvl, start_value)` overrides.
    pub start_overrides: Vec<(u8, u32)>,
}

/// Parsed `<style:page-layout>` geometry and columns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OdtPageLayout {
    /// Layout name (`style:name`).
    pub name: String,
    /// Page width in twips.
    pub width_twips: i32,
    /// Page height in twips.
    pub height_twips: i32,
    /// Landscape flag (`style:print-orientation="landscape"`).
    pub landscape: bool,
    /// Top margin in twips.
    pub margin_top_twips: i32,
    /// Right margin in twips.
    pub margin_right_twips: i32,
    /// Bottom margin in twips.
    pub margin_bottom_twips: i32,
    /// Left margin in twips.
    pub margin_left_twips: i32,
    /// Header distance from top edge in twips.
    pub header_dist_twips: i32,
    /// Footer distance from bottom edge in twips.
    pub footer_dist_twips: i32,
    /// Number of columns (`>= 1`).
    pub col_count: u16,
    /// Inter-column gap in twips.
    pub col_space_twips: i32,
    /// Whether a vertical column separator line is drawn.
    pub col_sep: bool,
    /// Optional explicit page number format (`style:num-format`).
    pub page_num_fmt: Option<&'static str>,
    /// Optional explicit starting page number (`style:first-page-number`).
    pub first_page_number: Option<u32>,
    /// Right-to-left section direction (`style:writing-mode="rl-tb"`/`"rl"`).
    pub bidi_rtl: bool,
    /// Page borders (`fo:border*` / `fo:padding*` on `<style:page-layout-properties>`).
    pub borders: OdtBorders,
    /// Page background color (`fo:background-color` -> `"RRGGBB"`).
    pub background_color: Option<String>,
}

impl Default for OdtPageLayout {
    fn default() -> Self {
        Self {
            name: String::new(),
            width_twips: DEFAULT_PAGE_WIDTH_TWIPS,
            height_twips: DEFAULT_PAGE_HEIGHT_TWIPS,
            landscape: false,
            margin_top_twips: DEFAULT_PAGE_MARGIN_TWIPS,
            margin_right_twips: DEFAULT_PAGE_MARGIN_TWIPS,
            margin_bottom_twips: DEFAULT_PAGE_MARGIN_TWIPS,
            margin_left_twips: DEFAULT_PAGE_MARGIN_TWIPS,
            header_dist_twips: DEFAULT_HF_DIST_TWIPS,
            footer_dist_twips: DEFAULT_HF_DIST_TWIPS,
            col_count: 1,
            col_space_twips: 720,
            col_sep: false,
            page_num_fmt: None,
            first_page_number: None,
            bidi_rtl: false,
            borders: OdtBorders::default(),
            background_color: None,
        }
    }
}

/// Parsed `<style:master-page>` containing header/footer XML fragments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OdtMasterPage {
    /// Master page name (`style:name`).
    pub name: String,
    /// Referenced `<style:page-layout>` name (`style:page-layout-name`).
    pub page_layout_name: String,
    /// Optional next master page name (`style:next-style-name`).
    pub next_style_name: Option<String>,
    /// Default header element (`<style:header>`).
    pub header: Option<RawXmlElement>,
    /// First-page header element (`<style:header-first>` / `<loext:header-first>`).
    pub header_first: Option<RawXmlElement>,
    /// Left/even-page header element (`<style:header-left>`).
    pub header_left: Option<RawXmlElement>,
    /// Default footer element (`<style:footer>`).
    pub footer: Option<RawXmlElement>,
    /// First-page footer element (`<style:footer-first>` / `<loext:footer-first>`).
    pub footer_first: Option<RawXmlElement>,
    /// Left/even-page footer element (`<style:footer-left>`).
    pub footer_left: Option<RawXmlElement>,
}

/// Parsed `<text:notes-configuration>` defaults for footnotes or endnotes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OdtNoteConfig {
    /// OOXML `<w:numFmt w:val="..."/>`.
    pub num_fmt: Option<&'static str>,
    /// OOXML `<w:numStart w:val="..."/>` (`1`-based).
    pub start_at: Option<u32>,
    /// OOXML `<w:pos w:val="..."/>` (`"pageBottom"` / `"docEnd"`).
    pub position: Option<&'static str>,
    /// OOXML `<w:numRestart w:val="..."/>` (`"continuous"` / `"eachSect"` / `"eachPage"`).
    pub restart: Option<&'static str>,
}

/// Resolved paragraph style splitting nearest named OOXML `pStyle` from flattened auto overrides.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ResolvedOdtParaStyle {
    /// Nearest named OOXML `w:styleId` (for `<w:pStyle w:val="..."/>`), if any.
    pub p_style_id: Option<String>,
    /// Flattened direct paragraph properties from automatic styles.
    pub direct_para_props: OdtParaProps,
    /// Flattened direct character properties inherited by runs inside this paragraph.
    pub direct_text_props: OdtTextProps,
    /// Effective font size in half-points after resolving named + automatic styles.
    pub effective_font_size_hp: u32,
    /// Nearest resolved master-page switch (`style:master-page-name`), if any.
    pub master_page_name: Option<String>,
    /// Effective list-style binding (`style:list-style-name`), if non-empty.
    pub list_style_name: Option<String>,
    /// Outline level already carried by the nearest named OOXML `pStyle`, if any.
    pub named_outline_lvl: Option<u8>,
    /// Effective drop cap across the resolved style chain (used to split drop-cap paragraph).
    pub effective_drop_cap: Option<OdtDropCap>,
}

/// Resolved character run style splitting nearest named OOXML `rStyle` from flattened auto overrides.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ResolvedOdtTextStyle {
    /// Nearest named OOXML character `w:styleId` (for `<w:rStyle w:val="..."/>`), if any.
    pub r_style_id: Option<String>,
    /// Flattened direct character properties from automatic styles.
    pub direct_text_props: OdtTextProps,
    /// Effective font size in half-points.
    pub effective_font_size_hp: u32,
}

#[derive(Debug, Clone, Default)]
struct OdtStyleDef {
    name: String,
    display_name: Option<String>,
    family: Option<OdtStyleFamily>,
    parent_style_name: Option<String>,
    next_style_name: Option<String>,
    master_page_name: Option<String>,
    list_style_name: Option<String>,
    is_named: bool,
    para_props: OdtParaProps,
    text_props: OdtTextProps,
    table_props: OdtTableProps,
    table_col_props: OdtTableColProps,
    table_row_props: OdtTableRowProps,
    table_cell_props: OdtTableCellProps,
    graphic_props: OdtGraphicProps,
    graphic_flags: GraphicSetFlags,
}

/// Catalog of all parsed ODF styles, fonts, lists, page layouts, master pages, and note configs.
#[derive(Debug, Clone)]
pub struct OdtStyleCatalog {
    is_unified: bool,
    styles_fonts: BTreeMap<String, String>,
    content_fonts: BTreeMap<String, String>,
    default_styles: BTreeMap<OdtStyleFamily, OdtStyleDef>,
    named_styles: BTreeMap<(OdtStyleFamily, String), OdtStyleDef>,
    styles_auto: BTreeMap<(OdtStyleFamily, String), OdtStyleDef>,
    content_auto: BTreeMap<(OdtStyleFamily, String), OdtStyleDef>,
    named_to_ooxml_id: BTreeMap<(OdtStyleFamily, String), String>,
    named_list_styles: BTreeMap<String, OdtListStyle>,
    styles_auto_lists: BTreeMap<String, OdtListStyle>,
    content_auto_lists: BTreeMap<String, OdtListStyle>,
    page_layouts: BTreeMap<String, OdtPageLayout>,
    master_pages: BTreeMap<String, OdtMasterPage>,
    first_master_page: Option<String>,
    footnote_config: Option<OdtNoteConfig>,
    endnote_config: Option<OdtNoteConfig>,
    outline_levels: BTreeMap<u8, OdtListLevel>,
    line_numbering: Option<OdtLineNumbering>,
    default_text_hyphenation: OdtHyphenationProps,
    warnings: Vec<ImportWarning>,
}

struct StyleParseState {
    count: usize,
    next_abstract_num_id: u32,
}

impl StyleParseState {
    fn bump(&mut self, label: &str) -> Result<(), IoError> {
        self.count = self.count.saturating_add(1);
        if self.count > MAX_ODT_STYLES {
            return Err(IoError::LimitExceeded(format!(
                "ODT {label} count {} exceeds MAX_ODT_STYLES {MAX_ODT_STYLES}",
                self.count
            )));
        }
        Ok(())
    }
}

mod paragraph;

mod style;

mod xml;
use self::xml::{
    apply_hyphenation_attr, element_children, hyphenation_from_para, merge_auto_text_delta,
    odf_attr, push_style_warning, resolve_font_size_hp, write_default_bullet_abstract_num,
    write_default_decimal_abstract_num, write_odt_abstract_num,
};
pub use self::xml::{
    write_borders_xml, write_pg_borders_xml, write_ppr_inner_xml, write_rpr_inner_xml,
    write_tbl_pr_inner_xml,
};

mod props;
use self::props::{
    parse_graphic_props, parse_list_level_props, parse_para_props, parse_table_cell_props,
    parse_table_col_props, parse_table_props, parse_table_row_props, parse_text_props,
    parse_text_props_with_hyph,
};

mod page_layout_attr;
pub use self::page_layout_attr::sanitize_ooxml_style_id;
use self::page_layout_attr::{
    apply_border_attr, build_bcp47_tag, canonical_ooxml_display_name, clean_font_family,
    deduplicate_style_id, heading_level_from_style_id, parse_master_page, parse_nonneg_emu,
    parse_odf_font_style, parse_odf_font_weight, parse_odf_keep, parse_odf_page_break,
    parse_odf_shading_hex, parse_odf_text_bg, parse_odf_text_position, parse_odf_widow_orphan,
    parse_odf_writing_mode_rtl, parse_page_layout, resolve_odf_line_spacing,
    well_known_ooxml_style_id,
};

#[cfg(test)]
mod tests;
