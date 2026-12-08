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

impl OdtStyleCatalog {
    /// Parses ODF style sections from optional `styles.xml` and required `content.xml` roots.
    ///
    /// # Errors
    ///
    /// Returns [`IoError::LimitExceeded`] when total parsed style definitions exceed [`MAX_ODT_STYLES`].
    pub fn parse(
        styles_root: Option<&RawXmlElement>,
        content_root: &RawXmlElement,
    ) -> Result<Self, IoError> {
        let mut cat = Self {
            is_unified: styles_root.is_none() && content_root.local_name.as_ref() == "document",
            styles_fonts: BTreeMap::new(),
            content_fonts: BTreeMap::new(),
            default_styles: BTreeMap::new(),
            named_styles: BTreeMap::new(),
            styles_auto: BTreeMap::new(),
            content_auto: BTreeMap::new(),
            named_to_ooxml_id: BTreeMap::new(),
            named_list_styles: BTreeMap::new(),
            styles_auto_lists: BTreeMap::new(),
            content_auto_lists: BTreeMap::new(),
            page_layouts: BTreeMap::new(),
            master_pages: BTreeMap::new(),
            first_master_page: None,
            footnote_config: None,
            endnote_config: None,
            outline_levels: BTreeMap::new(),
            line_numbering: None,
            default_text_hyphenation: OdtHyphenationProps::default(),
            warnings: Vec::new(),
        };
        let mut state = StyleParseState {
            count: 0,
            next_abstract_num_id: 3,
        };

        if let Some(sr) = styles_root {
            cat.ingest_styles_xml(sr, &mut state)?;
        }
        cat.ingest_content_xml(content_root, &mut state)?;
        cat.assign_ooxml_style_ids();
        Ok(cat)
    }

    /// Returns bounded repair/loss warnings accumulated while parsing ODT styles.
    #[must_use]
    pub fn warnings(&self) -> &[ImportWarning] {
        &self.warnings
    }

    /// Returns parsed `<text:linenumbering-configuration>`, if enabled and present.
    #[must_use]
    pub fn line_numbering(&self) -> Option<OdtLineNumbering> {
        self.line_numbering
    }

    /// Returns the primary document page background RGB hex (`"RRGGBB"`), if set on any layout.
    #[must_use]
    pub fn page_background_color(&self) -> Option<&str> {
        self.default_master_page()
            .and_then(|mp| self.page_layout(&mp.page_layout_name))
            .and_then(|pl| pl.background_color.as_deref())
            .or_else(|| {
                self.page_layouts
                    .values()
                    .find_map(|pl| pl.background_color.as_deref())
            })
    }

    /// Resolves document-wide [`HyphenationSettings`] from ODF default/Standard/style properties.
    #[must_use]
    pub fn hyphenation_settings(&self) -> HyphenationSettings {
        let mut hyph = self.default_text_hyphenation;
        if let Some(p_def) = self.default_styles.get(&OdtStyleFamily::Paragraph) {
            hyph.merge_from(&hyphenation_from_para(&p_def.para_props));
        }
        if let Some(std_def) = self
            .named_styles
            .get(&(OdtStyleFamily::Paragraph, "Standard".to_owned()))
        {
            let std_h = hyphenation_from_para(&std_def.para_props);
            if hyph.hyphenate.is_none() && std_h.hyphenate.is_some() {
                hyph.hyphenate = std_h.hyphenate;
            }
            if std_h.remain_char_count.is_some() {
                hyph.remain_char_count = std_h.remain_char_count;
            }
            if std_h.push_char_count.is_some() {
                hyph.push_char_count = std_h.push_char_count;
            }
            if std_h.ladder_count.is_some() {
                hyph.ladder_count = std_h.ladder_count;
            }
        }
        self.fill_fallback_hyphenation_limits(&mut hyph);

        let mut hs = HyphenationSettings::default();
        if hyph.hyphenate == Some(true) {
            hs.auto_hyphenation = true;
        }
        if let Some(limit) = hyph.ladder_count {
            hs.consecutive_hyphen_limit = limit.min(HyphenationSettings::MAX_CONSECUTIVE_LIMIT);
        }
        if let Some(rem) = hyph.remain_char_count {
            hs.min_leading_chars = rem.clamp(
                HyphenationSettings::MIN_EDGE_CHARS,
                HyphenationSettings::MAX_EDGE_CHARS,
            );
        }
        if let Some(push) = hyph.push_char_count {
            hs.min_trailing_chars = push.clamp(
                HyphenationSettings::MIN_EDGE_CHARS,
                HyphenationSettings::MAX_EDGE_CHARS,
            );
        }
        let combined = u16::from(hs.min_leading_chars) + u16::from(hs.min_trailing_chars);
        if combined > u16::from(hs.min_word_length) {
            hs.min_word_length =
                combined.min(u16::from(HyphenationSettings::MAX_WORD_LENGTH)) as u8;
        }
        hs
    }

    fn fill_fallback_hyphenation_limits(&self, hyph: &mut OdtHyphenationProps) {
        let styles_iter = self
            .named_styles
            .values()
            .chain(self.styles_auto.values())
            .chain(self.content_auto.values());
        for def in styles_iter {
            if hyph.remain_char_count.is_none() {
                hyph.remain_char_count = def.para_props.hyphenation_remain_char_count;
            }
            if hyph.push_char_count.is_none() {
                hyph.push_char_count = def.para_props.hyphenation_push_char_count;
            }
            if hyph.ladder_count.is_none() {
                hyph.ladder_count = def.para_props.hyphenation_ladder_count;
            }
        }
    }

    fn push_warning(&mut self, part: Option<&str>, message: impl Into<String>) {
        push_style_warning(&mut self.warnings, part, message);
    }

    /// Returns the resolved font family name for `font_name`, falling back to `font_name` itself.
    #[must_use]
    pub fn resolve_font_family(&self, scope: OdtStyleScope, font_name: &str) -> String {
        let primary = match scope {
            OdtStyleScope::Content => &self.content_fonts,
            OdtStyleScope::MasterHeaderFooter => &self.styles_fonts,
        };
        primary
            .get(font_name)
            .or_else(|| self.styles_fonts.get(font_name))
            .or_else(|| self.content_fonts.get(font_name))
            .cloned()
            .unwrap_or_else(|| clean_font_family(font_name))
    }

    /// Returns parsed `<text:notes-configuration>` for footnotes, if present.
    #[must_use]
    pub fn footnote_config(&self) -> Option<&OdtNoteConfig> {
        self.footnote_config.as_ref()
    }

    /// Returns parsed `<text:notes-configuration>` for endnotes, if present.
    #[must_use]
    pub fn endnote_config(&self) -> Option<&OdtNoteConfig> {
        self.endnote_config.as_ref()
    }

    /// Looks up a master page by ODF `style:name`.
    #[must_use]
    pub fn master_page(&self, name: &str) -> Option<&OdtMasterPage> {
        self.master_pages.get(name)
    }

    /// Returns all parsed `<style:master-page>` definitions keyed by `style:name`.
    #[must_use]
    pub fn master_pages(&self) -> &BTreeMap<String, OdtMasterPage> {
        &self.master_pages
    }

    /// Returns `<style:paragraph-properties style:tab-stop-distance="..."/>` from default paragraph
    /// style, if set.
    #[must_use]
    pub fn default_tab_stop_twips(&self) -> Option<i32> {
        self.default_styles
            .get(&OdtStyleFamily::Paragraph)
            .and_then(|d| d.para_props.default_tab_stop_twips)
    }

    /// Returns the default document master page (`"Standard"` if defined, else first authored).
    #[must_use]
    pub fn default_master_page(&self) -> Option<&OdtMasterPage> {
        self.master_pages
            .get("Standard")
            .or_else(|| {
                self.first_master_page
                    .as_deref()
                    .and_then(|n| self.master_pages.get(n))
            })
            .or_else(|| self.master_pages.values().next())
    }

    /// Looks up a page layout by ODF `style:name`.
    #[must_use]
    pub fn page_layout(&self, name: &str) -> Option<&OdtPageLayout> {
        self.page_layouts.get(name)
    }

    /// Looks up a list style in `scope` (checking scope-local automatic list styles then named ones).
    #[must_use]
    pub fn resolve_list_style(&self, scope: OdtStyleScope, name: &str) -> Option<&OdtListStyle> {
        let auto_map = match scope {
            OdtStyleScope::Content => &self.content_auto_lists,
            OdtStyleScope::MasterHeaderFooter => {
                if self.is_unified && self.styles_auto_lists.is_empty() {
                    &self.content_auto_lists
                } else {
                    &self.styles_auto_lists
                }
            }
        };
        auto_map
            .get(name)
            .or_else(|| self.named_list_styles.get(name))
    }

    /// Maps an ODF named style `(family, name)` to its sanitized OOXML `w:styleId`.
    #[must_use]
    pub fn ooxml_style_id(&self, family: OdtStyleFamily, name: &str) -> Option<&str> {
        self.named_to_ooxml_id
            .get(&(family, name.to_owned()))
            .map(String::as_str)
    }

    /// Resolves paragraph style `style_name` in `scope`, separating nearest named OOXML `pStyle`
    /// from flattened automatic properties.
    #[must_use]
    pub fn resolve_paragraph(
        &self,
        scope: OdtStyleScope,
        style_name: Option<&str>,
    ) -> ResolvedOdtParaStyle {
        let base_hp = self.default_paragraph_font_size_hp(scope);
        let Some(name) = style_name.filter(|s| !s.is_empty()) else {
            return ResolvedOdtParaStyle {
                effective_font_size_hp: base_hp,
                ..ResolvedOdtParaStyle::default()
            };
        };

        let chain = self.collect_style_chain(scope, OdtStyleFamily::Paragraph, name);
        if chain.is_empty() {
            return ResolvedOdtParaStyle {
                effective_font_size_hp: base_hp,
                ..ResolvedOdtParaStyle::default()
            };
        }

        let named_idx = chain.iter().rposition(|def| def.is_named);
        let p_style_id = named_idx.and_then(|idx| {
            self.ooxml_style_id(OdtStyleFamily::Paragraph, &chain[idx].name)
                .map(str::to_owned)
        });

        let mut full_text = self.default_paragraph_text_props(scope);
        let mut named_outline_lvl = None;
        for def in chain.iter().take(named_idx.map_or(0, |i| i + 1)) {
            full_text.merge_from(&def.text_props, base_hp);
            if def.para_props.outline_lvl.is_some() {
                named_outline_lvl = def.para_props.outline_lvl;
            }
        }
        if named_outline_lvl.is_none()
            && let Some(id) = p_style_id.as_deref()
        {
            named_outline_lvl = heading_level_from_style_id(id).map(|l| l - 1);
        }

        let auto_start = named_idx.map_or(0, |i| i + 1);
        let mut direct_para = OdtParaProps::default();
        let mut direct_text = OdtTextProps::default();
        let mut master_page_name = None;
        let mut list_style_name = None;
        let mut effective_drop_cap = None;

        for def in &chain {
            if let Some(mp) = &def.master_page_name {
                master_page_name = if mp.is_empty() {
                    None
                } else {
                    Some(mp.clone())
                };
            }
            if let Some(ls) = &def.list_style_name {
                list_style_name = if ls.is_empty() {
                    None
                } else {
                    Some(ls.clone())
                };
            }
            if let Some(dc) = &def.para_props.drop_cap {
                effective_drop_cap = Some(dc.clone());
            }
        }

        for def in &chain[auto_start..] {
            direct_para.merge_from(&def.para_props);
            let parent_hp = full_text.font_size_hp.unwrap_or(base_hp);
            full_text.merge_from(&def.text_props, base_hp);
            merge_auto_text_delta(&mut direct_text, &def.text_props, parent_hp);
        }

        let effective_hp = full_text.font_size_hp.unwrap_or(base_hp);
        if let Some(dc) = &mut effective_drop_cap
            && dc.font_family.is_none()
            && let Some(sname) = dc.style_name.as_deref()
        {
            let resolved_dc = self.resolve_text(scope, Some(sname), effective_hp);
            dc.font_family = resolved_dc.direct_text_props.font_family.or_else(|| {
                resolved_dc.r_style_id.as_deref().and_then(|id| {
                    self.resolve_named_text_props(scope, id, effective_hp)
                        .font_family
                })
            });
        }

        ResolvedOdtParaStyle {
            p_style_id,
            direct_para_props: direct_para,
            direct_text_props: direct_text,
            effective_font_size_hp: effective_hp,
            master_page_name,
            list_style_name,
            named_outline_lvl,
            effective_drop_cap,
        }
    }

    /// Resolves character style `style_name` in `scope`, scaling `%` font sizes against parent or
    /// `enclosing_hp`.
    #[must_use]
    pub fn resolve_text(
        &self,
        scope: OdtStyleScope,
        style_name: Option<&str>,
        enclosing_hp: u32,
    ) -> ResolvedOdtTextStyle {
        let Some(name) = style_name.filter(|s| !s.is_empty()) else {
            return ResolvedOdtTextStyle {
                effective_font_size_hp: enclosing_hp,
                ..ResolvedOdtTextStyle::default()
            };
        };

        let chain = self.collect_style_chain(scope, OdtStyleFamily::Text, name);
        if chain.is_empty() {
            return ResolvedOdtTextStyle {
                effective_font_size_hp: enclosing_hp,
                ..ResolvedOdtTextStyle::default()
            };
        }

        let named_idx = chain.iter().rposition(|def| def.is_named);
        let r_style_id = named_idx.and_then(|idx| {
            self.ooxml_style_id(OdtStyleFamily::Text, &chain[idx].name)
                .map(str::to_owned)
        });

        let mut full_hp = enclosing_hp;
        for def in chain.iter().take(named_idx.map_or(0, |i| i + 1)) {
            if let Some(raw) = &def.text_props.font_size_raw
                && let Some(hp) = resolve_font_size_hp(raw, full_hp)
            {
                full_hp = hp;
            }
        }

        let auto_start = named_idx.map_or(0, |i| i + 1);
        let mut direct_text = OdtTextProps::default();
        for def in &chain[auto_start..] {
            let prev_hp = full_hp;
            if let Some(raw) = &def.text_props.font_size_raw
                && let Some(hp) = resolve_font_size_hp(raw, prev_hp)
            {
                full_hp = hp;
            }
            merge_auto_text_delta(&mut direct_text, &def.text_props, prev_hp);
        }

        ResolvedOdtTextStyle {
            r_style_id,
            direct_text_props: direct_text,
            effective_font_size_hp: full_hp,
        }
    }

    /// Resolves flattened table properties for `style_name` in `scope`.
    #[must_use]
    pub fn resolve_table(&self, scope: OdtStyleScope, style_name: Option<&str>) -> OdtTableProps {
        let mut out = self
            .default_styles
            .get(&OdtStyleFamily::Table)
            .map(|d| d.table_props.clone())
            .unwrap_or_default();
        if let Some(name) = style_name.filter(|s| !s.is_empty()) {
            for def in self.collect_style_chain(scope, OdtStyleFamily::Table, name) {
                out.merge_from(&def.table_props);
            }
        }
        out
    }

    /// Resolves flattened table-column properties for `style_name` in `scope`.
    #[must_use]
    pub fn resolve_table_col(
        &self,
        scope: OdtStyleScope,
        style_name: Option<&str>,
    ) -> OdtTableColProps {
        let mut out = OdtTableColProps::default();
        if let Some(name) = style_name.filter(|s| !s.is_empty()) {
            for def in self.collect_style_chain(scope, OdtStyleFamily::TableColumn, name) {
                out.merge_from(&def.table_col_props);
            }
        }
        out
    }

    /// Resolves flattened table-row properties for `style_name` in `scope`.
    #[must_use]
    pub fn resolve_table_row(
        &self,
        scope: OdtStyleScope,
        style_name: Option<&str>,
    ) -> OdtTableRowProps {
        let mut out = OdtTableRowProps::default();
        if let Some(name) = style_name.filter(|s| !s.is_empty()) {
            for def in self.collect_style_chain(scope, OdtStyleFamily::TableRow, name) {
                out.merge_from(&def.table_row_props);
            }
        }
        out
    }

    /// Resolves flattened table-cell properties for `style_name` in `scope`.
    #[must_use]
    pub fn resolve_table_cell(
        &self,
        scope: OdtStyleScope,
        style_name: Option<&str>,
    ) -> OdtTableCellProps {
        let mut out = self
            .default_styles
            .get(&OdtStyleFamily::TableCell)
            .map(|d| d.table_cell_props.clone())
            .unwrap_or_default();
        if let Some(name) = style_name.filter(|s| !s.is_empty()) {
            for def in self.collect_style_chain(scope, OdtStyleFamily::TableCell, name) {
                out.merge_from(&def.table_cell_props);
            }
        }
        out
    }

    /// Resolves flattened graphic properties for `style_name` in `scope`.
    #[must_use]
    pub fn resolve_graphic(
        &self,
        scope: OdtStyleScope,
        style_name: Option<&str>,
    ) -> OdtGraphicProps {
        let mut out = self
            .default_styles
            .get(&OdtStyleFamily::Graphic)
            .map(|d| d.graphic_props.clone())
            .unwrap_or_default();
        if let Some(name) = style_name.filter(|s| !s.is_empty()) {
            for def in self.collect_style_chain(scope, OdtStyleFamily::Graphic, name) {
                out.merge_from(&def.graphic_props, &def.graphic_flags);
            }
        }
        out
    }

    /// Returns flattened named text properties for an OOXML character `w:styleId` (used when
    /// nested character styles shadow an outer `w:rStyle`), including the built-in `"Hyperlink"`,
    /// `"FootnoteReference"`, and `"EndnoteReference"` fallbacks when ODF styles did not define
    /// them.
    #[must_use]
    pub fn resolve_named_text_props(
        &self,
        scope: OdtStyleScope,
        ooxml_style_id: &str,
        enclosing_hp: u32,
    ) -> OdtTextProps {
        if let Some(def) = self.find_named_by_ooxml_id(OdtStyleFamily::Text, ooxml_style_id) {
            let mut acc = OdtTextProps::default();
            for link_def in self.collect_style_chain(scope, OdtStyleFamily::Text, &def.name) {
                acc.merge_from(&link_def.text_props, enclosing_hp);
            }
            return acc;
        }
        match ooxml_style_id {
            "Hyperlink" => OdtTextProps {
                color: Some("0563C1".to_owned()),
                underline: Some(OdtUnderline {
                    spec: ooxml_underline_to_odf("single"),
                    color_hex: None,
                }),
                ..OdtTextProps::default()
            },
            "FootnoteReference" | "EndnoteReference" => OdtTextProps {
                vert_align: Some(OdtVertAlign::Superscript),
                ..OdtTextProps::default()
            },
            _ => OdtTextProps::default(),
        }
    }

    /// Generates `word/styles.xml` deterministically in `BTreeMap` order.
    ///
    /// # Errors
    ///
    /// Returns [`IoError::Store`] if any attribute contains forbidden XML 1.0 characters.
    pub fn build_styles_xml(&self) -> Result<String, IoError> {
        let mut xml = String::with_capacity(4096);
        let _ = write!(
            xml,
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}">"#
        );

        self.write_doc_defaults_xml(&mut xml)?;
        let emitted_ids = self.collect_emitted_style_ids();
        self.write_core_builtin_styles(&mut xml, &emitted_ids)?;
        self.write_custom_named_styles(&mut xml, &emitted_ids)?;
        xml.push_str("</w:styles>");
        Ok(xml)
    }

    /// Generates `word/numbering.xml` from parsed `<text:list-style>` definitions and concrete
    /// `num_instances`.
    ///
    /// # Errors
    ///
    /// Returns [`IoError::Store`] if bullet/prefix/suffix strings contain invalid XML 1.0 characters.
    pub fn build_numbering_xml(
        &self,
        num_instances: &[OoxmlNumInstance],
    ) -> Result<String, IoError> {
        let mut xml = String::with_capacity(2048);
        let _ = write!(
            xml,
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:numbering xmlns:w="{WML_NS}">"#
        );

        let uses_default_bullet = num_instances.iter().any(|i| i.abstract_num_id == 1);
        let uses_default_decimal = num_instances.iter().any(|i| i.abstract_num_id == 2);
        if uses_default_bullet {
            write_default_bullet_abstract_num(&mut xml);
        }
        if uses_default_decimal {
            write_default_decimal_abstract_num(&mut xml);
        }

        let mut by_abs_id: BTreeMap<u32, &OdtListStyle> = BTreeMap::new();
        for list_style in self
            .named_list_styles
            .values()
            .chain(self.styles_auto_lists.values())
            .chain(self.content_auto_lists.values())
        {
            by_abs_id
                .entry(list_style.abstract_num_id)
                .or_insert(list_style);
        }

        let mut abs_remap: BTreeMap<u32, u32> = BTreeMap::new();
        let mut next_dense_abs: u32 = 3;
        for inst in num_instances {
            let orig = inst.abstract_num_id;
            if orig >= 3 && by_abs_id.contains_key(&orig) && !abs_remap.contains_key(&orig) {
                abs_remap.insert(orig, next_dense_abs);
                if let Some(list_style) = by_abs_id.get(&orig) {
                    write_odt_abstract_num(&mut xml, list_style, next_dense_abs)?;
                }
                next_dense_abs = next_dense_abs.saturating_add(1);
            }
        }

        let mut seen_nums = BTreeSet::new();
        for inst in num_instances {
            if !seen_nums.insert(inst.num_id) {
                continue;
            }
            let mapped_abs = abs_remap
                .get(&inst.abstract_num_id)
                .copied()
                .unwrap_or(inst.abstract_num_id);
            let _ = write!(
                xml,
                r#"<w:num w:numId="{}"><w:abstractNumId w:val="{mapped_abs}"/>"#,
                inst.num_id
            );
            for (ilvl, start_val) in &inst.start_overrides {
                let _ = write!(
                    xml,
                    r#"<w:lvlOverride w:ilvl="{ilvl}"><w:startOverride w:val="{start_val}"/></w:lvlOverride>"#
                );
            }
            xml.push_str("</w:num>");
        }

        xml.push_str("</w:numbering>");
        Ok(xml)
    }

    fn default_paragraph_text_props(&self, scope: OdtStyleScope) -> OdtTextProps {
        let _ = scope;
        self.default_styles
            .get(&OdtStyleFamily::Paragraph)
            .map(|d| d.text_props.clone())
            .unwrap_or_default()
    }

    fn default_paragraph_font_size_hp(&self, scope: OdtStyleScope) -> u32 {
        let _ = scope;
        self.default_styles
            .get(&OdtStyleFamily::Paragraph)
            .and_then(|d| d.text_props.font_size_hp)
            .or_else(|| {
                self.default_styles
                    .get(&OdtStyleFamily::Text)
                    .and_then(|d| d.text_props.font_size_hp)
            })
            .unwrap_or(DEFAULT_FONT_SIZE_HP)
    }

    fn lookup_style(
        &self,
        scope: OdtStyleScope,
        family: OdtStyleFamily,
        name: &str,
    ) -> Option<&OdtStyleDef> {
        let auto_map = match scope {
            OdtStyleScope::Content => &self.content_auto,
            OdtStyleScope::MasterHeaderFooter => {
                if self.is_unified {
                    &self.content_auto
                } else {
                    &self.styles_auto
                }
            }
        };
        let key = (family, name.to_owned());
        auto_map.get(&key).or_else(|| self.named_styles.get(&key))
    }

    /// Collects the inheritance chain root-first, cycle-guarded and capped at `MAX_STYLE_CHAIN_DEPTH`.
    fn collect_style_chain<'a>(
        &'a self,
        scope: OdtStyleScope,
        family: OdtStyleFamily,
        start_name: &str,
    ) -> Vec<&'a OdtStyleDef> {
        let mut tip_first = Vec::new();
        let mut visited = BTreeSet::new();
        let mut cur = Some(start_name.to_owned());

        while let Some(name) = cur {
            if tip_first.len() >= MAX_STYLE_CHAIN_DEPTH || !visited.insert(name.clone()) {
                break;
            }
            let Some(def) = self.lookup_style(scope, family, &name) else {
                break;
            };
            cur = def.parent_style_name.clone();
            tip_first.push(def);
        }
        tip_first.reverse();
        tip_first
    }

    fn ingest_styles_xml(
        &mut self,
        root: &RawXmlElement,
        state: &mut StyleParseState,
    ) -> Result<(), IoError> {
        for child in element_children(root) {
            match child.local_name.as_ref() {
                "font-face-decls" if child.namespace.as_str() == ODF_OFFICE_NS => {
                    self.parse_font_face_decls(child, OdtStyleScope::MasterHeaderFooter)?;
                }
                "styles" if child.namespace.as_str() == ODF_OFFICE_NS => {
                    self.parse_office_styles(child, state)?;
                }
                "automatic-styles" if child.namespace.as_str() == ODF_OFFICE_NS => {
                    self.parse_automatic_styles(child, OdtStyleScope::MasterHeaderFooter, state)?;
                }
                "master-styles" if child.namespace.as_str() == ODF_OFFICE_NS => {
                    self.parse_master_styles(child, state)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn ingest_content_xml(
        &mut self,
        root: &RawXmlElement,
        state: &mut StyleParseState,
    ) -> Result<(), IoError> {
        let is_unified = root.local_name.as_ref() == "document";
        for child in element_children(root) {
            if child.namespace.as_str() != ODF_OFFICE_NS {
                continue;
            }
            match child.local_name.as_ref() {
                "font-face-decls" => {
                    self.parse_font_face_decls(child, OdtStyleScope::Content)?;
                }
                "styles" if is_unified => {
                    self.parse_office_styles(child, state)?;
                }
                "automatic-styles" => {
                    self.parse_automatic_styles(child, OdtStyleScope::Content, state)?;
                }
                "master-styles" if is_unified => {
                    self.parse_master_styles(child, state)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn parse_font_face_decls(
        &mut self,
        container: &RawXmlElement,
        scope: OdtStyleScope,
    ) -> Result<(), IoError> {
        let target = match scope {
            OdtStyleScope::Content => &mut self.content_fonts,
            OdtStyleScope::MasterHeaderFooter => &mut self.styles_fonts,
        };
        for child in element_children(container) {
            if child.namespace.as_str() == ODF_STYLE_NS && child.local_name.as_ref() == "font-face"
            {
                if target.len() >= MAX_ODT_STYLES {
                    return Err(IoError::LimitExceeded(format!(
                        "ODT font-face count exceeds MAX_ODT_STYLES {MAX_ODT_STYLES}"
                    )));
                }
                if let Some(name) = odf_attr(child, ODF_STYLE_NS, "name") {
                    let family = odf_attr(child, ODF_SVG_NS, "font-family")
                        .map(clean_font_family)
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| name.to_owned());
                    target.insert(name.to_owned(), family);
                }
            }
        }
        Ok(())
    }

    fn parse_office_styles(
        &mut self,
        container: &RawXmlElement,
        state: &mut StyleParseState,
    ) -> Result<(), IoError> {
        for child in element_children(container) {
            let ns = child.namespace.as_str();
            let local = child.local_name.as_ref();
            if ns == ODF_STYLE_NS && local == "default-style" {
                state.bump("style")?;
                let (def, text_hyph) =
                    self.parse_style_elem(child, OdtStyleScope::MasterHeaderFooter, true);
                if let Some(fam) = def.family {
                    if fam == OdtStyleFamily::Text {
                        self.default_text_hyphenation.merge_from(&text_hyph);
                    }
                    self.default_styles.insert(fam, def);
                }
            } else if ns == ODF_STYLE_NS && local == "style" {
                state.bump("style")?;
                let (def, _) =
                    self.parse_style_elem(child, OdtStyleScope::MasterHeaderFooter, true);
                if let Some(fam) = def.family
                    && !def.name.is_empty()
                {
                    self.named_styles.insert((fam, def.name.clone()), def);
                }
            } else if ns == ODF_TEXT_NS && local == "list-style" {
                state.bump("list-style")?;
                if let Some(ls) =
                    self.parse_list_style_elem(child, OdtStyleScope::MasterHeaderFooter, state)
                {
                    self.named_list_styles.insert(ls.name.clone(), ls);
                }
            } else if ns == ODF_TEXT_NS && local == "notes-configuration" {
                self.parse_notes_configuration(child);
            } else if ns == ODF_TEXT_NS && local == "outline-style" {
                self.parse_outline_style(child, OdtStyleScope::MasterHeaderFooter);
            } else if ns == ODF_TEXT_NS && local == "linenumbering-configuration" {
                self.parse_line_numbering_configuration(child);
            }
        }
        Ok(())
    }

    fn parse_automatic_styles(
        &mut self,
        container: &RawXmlElement,
        scope: OdtStyleScope,
        state: &mut StyleParseState,
    ) -> Result<(), IoError> {
        for child in element_children(container) {
            let ns = child.namespace.as_str();
            let local = child.local_name.as_ref();
            if ns == ODF_STYLE_NS && local == "style" {
                state.bump("style")?;
                let (def, _) = self.parse_style_elem(child, scope, false);
                if let Some(fam) = def.family
                    && !def.name.is_empty()
                {
                    let map = match scope {
                        OdtStyleScope::Content => &mut self.content_auto,
                        OdtStyleScope::MasterHeaderFooter => &mut self.styles_auto,
                    };
                    map.insert((fam, def.name.clone()), def);
                }
            } else if ns == ODF_TEXT_NS && local == "list-style" {
                state.bump("list-style")?;
                if let Some(ls) = self.parse_list_style_elem(child, scope, state) {
                    let map = match scope {
                        OdtStyleScope::Content => &mut self.content_auto_lists,
                        OdtStyleScope::MasterHeaderFooter => &mut self.styles_auto_lists,
                    };
                    map.insert(ls.name.clone(), ls);
                }
            } else if ns == ODF_STYLE_NS && local == "page-layout" {
                state.bump("page-layout")?;
                let mut warnings = std::mem::take(&mut self.warnings);
                let pl = parse_page_layout(child, &mut warnings);
                self.warnings = warnings;
                if let Some(pl) = pl {
                    self.page_layouts.insert(pl.name.clone(), pl);
                }
            }
        }
        Ok(())
    }

    fn parse_master_styles(
        &mut self,
        container: &RawXmlElement,
        state: &mut StyleParseState,
    ) -> Result<(), IoError> {
        for child in element_children(container) {
            if child.namespace.as_str() == ODF_STYLE_NS
                && child.local_name.as_ref() == "master-page"
            {
                state.bump("master-page")?;
                if let Some(mp) = parse_master_page(child) {
                    if self.first_master_page.is_none() {
                        self.first_master_page = Some(mp.name.clone());
                    }
                    self.master_pages.insert(mp.name.clone(), mp);
                }
            }
        }
        Ok(())
    }

    fn parse_style_elem(
        &mut self,
        elem: &RawXmlElement,
        scope: OdtStyleScope,
        is_named: bool,
    ) -> (OdtStyleDef, OdtHyphenationProps) {
        let name = odf_attr(elem, ODF_STYLE_NS, "name")
            .unwrap_or("")
            .to_owned();
        let display_name = odf_attr(elem, ODF_STYLE_NS, "display-name").map(str::to_owned);
        let family = odf_attr(elem, ODF_STYLE_NS, "family").and_then(OdtStyleFamily::from_odf);
        let parent_style_name =
            odf_attr(elem, ODF_STYLE_NS, "parent-style-name").map(str::to_owned);
        let next_style_name = odf_attr(elem, ODF_STYLE_NS, "next-style-name").map(str::to_owned);
        let master_page_name = odf_attr(elem, ODF_STYLE_NS, "master-page-name").map(str::to_owned);
        let list_style_name = odf_attr(elem, ODF_STYLE_NS, "list-style-name").map(str::to_owned);
        let default_outline = odf_attr(elem, ODF_STYLE_NS, "default-outline-level")
            .and_then(|v| v.trim().parse::<u8>().ok())
            .filter(|n| (1..=9).contains(n))
            .map(|n| n - 1);

        let mut def = OdtStyleDef {
            name,
            display_name,
            family,
            parent_style_name,
            next_style_name,
            master_page_name,
            list_style_name,
            is_named,
            ..OdtStyleDef::default()
        };
        if let Some(lvl) = default_outline {
            def.para_props.outline_lvl = Some(lvl);
        }
        let mut text_hyph = OdtHyphenationProps::default();
        let mut warnings = std::mem::take(&mut self.warnings);

        for child in element_children(elem) {
            if child.namespace.as_str() != ODF_STYLE_NS {
                continue;
            }
            match child.local_name.as_ref() {
                "text-properties" => {
                    let (tp, hyph) = parse_text_props_with_hyph(
                        child,
                        |fname| self.resolve_font_family(scope, fname),
                        &mut warnings,
                    );
                    def.text_props = tp;
                    text_hyph.merge_from(&hyph);
                }
                "paragraph-properties" => {
                    let mut pp = parse_para_props(child, &mut warnings);
                    if pp.outline_lvl.is_none() {
                        pp.outline_lvl = def.para_props.outline_lvl;
                    }
                    def.para_props = pp;
                }
                "table-properties" => def.table_props = parse_table_props(child),
                "table-column-properties" => def.table_col_props = parse_table_col_props(child),
                "table-row-properties" => def.table_row_props = parse_table_row_props(child),
                "table-cell-properties" => def.table_cell_props = parse_table_cell_props(child),
                "graphic-properties" => {
                    let (gp, gf) = parse_graphic_props(child);
                    def.graphic_props = gp;
                    def.graphic_flags = gf;
                }
                _ => {}
            }
        }
        self.warnings = warnings;
        if def.family == Some(OdtStyleFamily::Paragraph) {
            def.para_props.apply_hyphenation(&text_hyph);
        }
        (def, text_hyph)
    }

    fn parse_list_style_elem(
        &self,
        elem: &RawXmlElement,
        scope: OdtStyleScope,
        state: &mut StyleParseState,
    ) -> Option<OdtListStyle> {
        let name = odf_attr(elem, ODF_STYLE_NS, "name")?.trim();
        if name.is_empty() {
            return None;
        }
        let abstract_num_id = state.next_abstract_num_id;
        state.next_abstract_num_id = state.next_abstract_num_id.saturating_add(1);

        let mut levels = BTreeMap::new();
        for child in element_children(elem) {
            if child.namespace.as_str() != ODF_TEXT_NS {
                continue;
            }
            if let Some(lvl) = self.parse_list_level_elem(child, scope) {
                levels.insert(lvl.level, lvl);
            }
        }
        Some(OdtListStyle {
            name: name.to_owned(),
            abstract_num_id,
            levels,
        })
    }

    fn parse_list_level_elem(
        &self,
        elem: &RawXmlElement,
        scope: OdtStyleScope,
    ) -> Option<OdtListLevel> {
        let local = elem.local_name.as_ref();
        let is_bullet = local == "list-level-style-bullet" || local == "list-level-style-image";
        let is_number = local == "list-level-style-number" || local == "outline-level-style";
        if !is_bullet && !is_number {
            return None;
        }
        let raw_lvl = odf_attr(elem, ODF_TEXT_NS, "level")
            .and_then(|v| v.trim().parse::<u8>().ok())
            .unwrap_or(1);
        if raw_lvl == 0 || raw_lvl > 9 {
            return None;
        }
        let ilvl = raw_lvl - 1;
        let num_fmt = if is_bullet {
            "bullet"
        } else {
            match odf_attr(elem, ODF_STYLE_NS, "num-format") {
                Some("") => "none",
                Some(raw) => odf_num_format_to_ooxml(raw).unwrap_or("decimal"),
                None => "decimal",
            }
        };
        let prefix = odf_attr(elem, ODF_STYLE_NS, "num-prefix")
            .unwrap_or("")
            .to_owned();
        let suffix = odf_attr(elem, ODF_STYLE_NS, "num-suffix")
            .unwrap_or("")
            .to_owned();
        let start_value = odf_attr(elem, ODF_TEXT_NS, "start-value")
            .and_then(|v| v.trim().parse::<u32>().ok())
            .filter(|v| *v >= 1)
            .unwrap_or(1);
        let bullet_char = odf_attr(elem, ODF_TEXT_NS, "bullet-char")
            .filter(|s| !s.is_empty())
            .unwrap_or("\u{2022}")
            .to_owned();
        let display_levels = odf_attr(elem, ODF_TEXT_NS, "display-levels")
            .and_then(|v| v.trim().parse::<u8>().ok())
            .unwrap_or(1)
            .clamp(1, raw_lvl);

        let default_left = (i32::from(ilvl) + 1) * 720;
        let mut indent_left = default_left;
        let mut hanging = 360i32;
        let mut suff = "tab";
        let mut text_props = None;

        for child in element_children(elem) {
            if child.namespace.as_str() != ODF_STYLE_NS {
                continue;
            }
            if child.local_name.as_ref() == "list-level-properties" {
                parse_list_level_props(child, &mut indent_left, &mut hanging, &mut suff);
            } else if child.local_name.as_ref() == "text-properties" {
                let tp = parse_text_props(child, |fname| self.resolve_font_family(scope, fname));
                if !tp.is_empty() {
                    text_props = Some(tp);
                }
            }
        }

        Some(OdtListLevel {
            level: ilvl,
            num_fmt,
            prefix,
            suffix,
            start_value,
            bullet_char,
            display_levels,
            indent_left_twips: indent_left,
            hanging_twips: hanging,
            suff,
            text_props,
        })
    }

    fn parse_outline_style(&mut self, elem: &RawXmlElement, scope: OdtStyleScope) {
        for child in element_children(elem) {
            if child.namespace.as_str() == ODF_TEXT_NS
                && let Some(lvl) = self.parse_list_level_elem(child, scope)
            {
                self.outline_levels.insert(lvl.level, lvl);
            }
        }
    }

    fn parse_notes_configuration(&mut self, elem: &RawXmlElement) {
        let note_class = odf_attr(elem, ODF_TEXT_NS, "note-class").unwrap_or("footnote");
        let num_fmt = odf_attr(elem, ODF_STYLE_NS, "num-format")
            .filter(|s| !s.trim().is_empty())
            .and_then(odf_num_format_to_ooxml);
        let start_at = odf_attr(elem, ODF_TEXT_NS, "start-value")
            .and_then(|v| v.trim().parse::<u32>().ok())
            .map(|v| v.max(1));
        let position = match (
            note_class,
            odf_attr(elem, ODF_TEXT_NS, "footnotes-position"),
        ) {
            ("footnote", Some("document")) => Some("docEnd"),
            ("footnote", Some("page")) => Some("pageBottom"),
            ("footnote", Some("text")) => Some("beneathText"),
            ("endnote", _) => Some("docEnd"),
            _ => None,
        };
        let restart = match odf_attr(elem, ODF_TEXT_NS, "start-numbering-at") {
            Some("document") => Some("continuous"),
            Some("chapter") => Some("eachSect"),
            Some("page") => Some("eachPage"),
            _ => None,
        };
        let cfg = OdtNoteConfig {
            num_fmt,
            start_at,
            position,
            restart,
        };
        if note_class == "endnote" {
            self.endnote_config = Some(cfg);
        } else {
            self.footnote_config = Some(cfg);
        }
    }

    fn parse_line_numbering_configuration(&mut self, elem: &RawXmlElement) {
        let enabled = match odf_attr(elem, ODF_TEXT_NS, "number-lines").map(str::trim) {
            Some("false") => false,
            Some("true") | None => true,
            Some(other) => {
                self.push_warning(
                    Some("styles.xml"),
                    format!("invalid text:number-lines `{other}` on linenumbering-configuration"),
                );
                true
            }
        };

        let count_by = match odf_attr(elem, ODF_TEXT_NS, "increment") {
            Some(raw) => match raw.trim().parse::<i32>() {
                Ok(v)
                    if (i32::from(LineNumberingSpec::MIN_COUNT_BY)
                        ..=i32::from(LineNumberingSpec::MAX_COUNT_BY))
                        .contains(&v) =>
                {
                    v as u16
                }
                Ok(v) => {
                    let clamped = v.clamp(
                        i32::from(LineNumberingSpec::MIN_COUNT_BY),
                        i32::from(LineNumberingSpec::MAX_COUNT_BY),
                    ) as u16;
                    self.push_warning(
                        Some("styles.xml"),
                        format!("clamped out-of-range ODT text:increment `{v}` to `{clamped}`"),
                    );
                    clamped
                }
                Err(_) => {
                    self.push_warning(
                        Some("styles.xml"),
                        format!("ignored non-numeric ODT text:increment `{raw}`"),
                    );
                    LineNumberingSpec::MIN_COUNT_BY
                }
            },
            None => LineNumberingSpec::MIN_COUNT_BY,
        };

        let distance_twips = match odf_attr(elem, ODF_TEXT_NS, "offset") {
            Some(raw) => match parse_odf_length_twips(raw) {
                Some(tw) if (0..=LineNumberingSpec::MAX_DISTANCE_TWIPS).contains(&tw) => Some(tw),
                Some(tw) => {
                    let clamped = tw.clamp(0, LineNumberingSpec::MAX_DISTANCE_TWIPS);
                    self.push_warning(
                        Some("styles.xml"),
                        format!(
                            "clamped out-of-range ODT text:offset `{raw}` to `{clamped}` twips"
                        ),
                    );
                    Some(clamped)
                }
                None => {
                    self.push_warning(
                        Some("styles.xml"),
                        format!("ignored malformed ODT text:offset `{raw}`"),
                    );
                    None
                }
            },
            None => None,
        };

        let restart_on_page = match odf_attr(elem, ODF_TEXT_NS, "restart-on-page").map(str::trim) {
            Some("false") => false,
            Some("true") | None => true,
            Some(other) => {
                self.push_warning(
                    Some("styles.xml"),
                    format!("invalid ODT text:restart-on-page `{other}`; defaulting to true"),
                );
                true
            }
        };

        if enabled {
            self.line_numbering = Some(OdtLineNumbering {
                count_by,
                distance_twips,
                restart_on_page,
            });
        } else {
            self.line_numbering = None;
        }
    }

    fn assign_ooxml_style_ids(&mut self) {
        let mut used = BTreeSet::new();
        for reserved in [
            "Normal",
            "DefaultParagraphFont",
            "TableNormal",
            "NoList",
            "Heading1",
            "Heading2",
            "Heading3",
            "Heading4",
            "Heading5",
            "Heading6",
            "Hyperlink",
            "FootnoteReference",
            "EndnoteReference",
        ] {
            used.insert(reserved.to_owned());
        }

        // First pass: map all well-known ODF styles cleanly so custom styles can't collide with them.
        let mut claimed_well_known = BTreeSet::new();
        for (family, name) in self.named_styles.keys() {
            if let Some(canonical) = well_known_ooxml_style_id(*family, name)
                && claimed_well_known.insert(canonical)
            {
                used.insert(canonical.to_owned());
                self.named_to_ooxml_id
                    .insert((*family, name.clone()), canonical.to_owned());
            }
        }
        // Fallback for Word-authored ODTs that define `Normal` (without `Standard`) or `DefaultParagraphFont`.
        if !claimed_well_known.contains("Normal")
            && self
                .named_styles
                .contains_key(&(OdtStyleFamily::Paragraph, "Normal".to_owned()))
        {
            claimed_well_known.insert("Normal");
            self.named_to_ooxml_id.insert(
                (OdtStyleFamily::Paragraph, "Normal".to_owned()),
                "Normal".to_owned(),
            );
        }
        if self
            .named_styles
            .contains_key(&(OdtStyleFamily::Text, "DefaultParagraphFont".to_owned()))
        {
            self.named_to_ooxml_id.insert(
                (OdtStyleFamily::Text, "DefaultParagraphFont".to_owned()),
                "DefaultParagraphFont".to_owned(),
            );
        }

        // Second pass: sanitize remaining named styles with deterministic collision suffixes.
        for (family, name) in self.named_styles.keys() {
            if self
                .named_to_ooxml_id
                .contains_key(&(*family, name.clone()))
            {
                continue;
            }
            let base = sanitize_ooxml_style_id(name);
            let unique = deduplicate_style_id(&base, &mut used);
            self.named_to_ooxml_id
                .insert((*family, name.clone()), unique);
        }
    }

    fn collect_emitted_style_ids(&self) -> BTreeMap<(OdtStyleFamily, String), String> {
        let mut out = BTreeMap::new();
        for (k, id) in &self.named_to_ooxml_id {
            if matches!(
                k.0,
                OdtStyleFamily::Paragraph | OdtStyleFamily::Text | OdtStyleFamily::Table
            ) {
                out.insert(k.clone(), id.clone());
            }
        }
        out
    }

    fn write_doc_defaults_xml(&self, xml: &mut String) -> Result<(), IoError> {
        let mut def_rpr = self
            .default_styles
            .get(&OdtStyleFamily::Text)
            .map(|d| d.text_props.clone())
            .unwrap_or_default();
        if let Some(p_def) = self.default_styles.get(&OdtStyleFamily::Paragraph) {
            let base = def_rpr.font_size_hp.unwrap_or(DEFAULT_FONT_SIZE_HP);
            def_rpr.merge_from(&p_def.text_props, base);
        }
        if def_rpr.font_family.is_none() {
            def_rpr.font_family = Some("Calibri".to_owned());
        }
        if def_rpr.font_size_hp.is_none() {
            def_rpr.font_size_hp = Some(22);
        }

        let mut def_ppr = self
            .default_styles
            .get(&OdtStyleFamily::Paragraph)
            .map(|d| d.para_props.clone())
            .unwrap_or_default();
        def_ppr.drop_cap = None;
        def_ppr.hyphenate = None;

        xml.push_str("<w:docDefaults><w:rPrDefault>");
        let mut rpr_inner = String::new();
        write_rpr_inner_xml(&mut rpr_inner, &def_rpr, None)?;
        if rpr_inner.is_empty() {
            xml.push_str("<w:rPr/>");
        } else {
            let _ = write!(xml, "<w:rPr>{rpr_inner}</w:rPr>");
        }
        xml.push_str("</w:rPrDefault><w:pPrDefault>");
        let mut ppr_inner = String::new();
        write_ppr_inner_xml(&mut ppr_inner, &def_ppr, None, None)?;
        if ppr_inner.is_empty() {
            xml.push_str("<w:pPr/>");
        } else {
            let _ = write!(xml, "<w:pPr>{ppr_inner}</w:pPr>");
        }
        xml.push_str("</w:pPrDefault></w:docDefaults>");
        Ok(())
    }

    fn find_named_by_ooxml_id(
        &self,
        family: OdtStyleFamily,
        target_id: &str,
    ) -> Option<&OdtStyleDef> {
        self.named_to_ooxml_id
            .iter()
            .find(|((fam, _), id)| *fam == family && id.as_str() == target_id)
            .and_then(|(k, _)| self.named_styles.get(k))
    }

    fn write_core_builtin_styles(
        &self,
        xml: &mut String,
        emitted_ids: &BTreeMap<(OdtStyleFamily, String), String>,
    ) -> Result<(), IoError> {
        let normal_def = self.find_named_by_ooxml_id(OdtStyleFamily::Paragraph, "Normal");
        self.write_normal_style(xml, normal_def)?;

        xml.push_str(
            r#"<w:style w:type="character" w:default="1" w:styleId="DefaultParagraphFont"><w:name w:val="Default Paragraph Font"/><w:uiPriority w:val="1"/><w:semiHidden/><w:unhideWhenUsed/></w:style>"#,
        );
        self.write_table_normal_style(xml)?;
        xml.push_str(
            r#"<w:style w:type="numbering" w:default="1" w:styleId="NoList"><w:name w:val="No List"/><w:uiPriority w:val="99"/><w:semiHidden/><w:unhideWhenUsed/></w:style>"#,
        );

        for level in 1..=6u8 {
            let style_id = format!("Heading{level}");
            let odf_def = self.find_named_by_ooxml_id(OdtStyleFamily::Paragraph, &style_id);
            self.write_heading_style(xml, level, &style_id, odf_def, emitted_ids)?;
        }

        // Built-in character styles keep a fixed position whether the ODF document defines them
        // or not, so a re-import of exported ODT (which always defines them) keeps the order.
        for (style_id, fallback) in BUILTIN_CHARACTER_STYLES {
            match self.find_named_by_ooxml_id(OdtStyleFamily::Text, style_id) {
                Some(def) => self.write_odt_style_entry(
                    xml,
                    OdtStyleFamily::Text,
                    style_id,
                    def,
                    emitted_ids,
                    None,
                )?,
                None => xml.push_str(fallback),
            }
        }
        Ok(())
    }

    fn write_normal_style(
        &self,
        xml: &mut String,
        odf_def: Option<&OdtStyleDef>,
    ) -> Result<(), IoError> {
        xml.push_str(r#"<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/>"#);
        if let Some(def) = odf_def {
            let mut pp = def.para_props.clone();
            pp.drop_cap = None;
            if pp.hyphenate == Some(true) {
                pp.hyphenate = None;
            }
            let mut ppr = String::new();
            write_ppr_inner_xml(&mut ppr, &pp, None, None)?;
            if !ppr.is_empty() {
                let _ = write!(xml, "<w:pPr>{ppr}</w:pPr>");
            }
            let base_hp = self.default_paragraph_font_size_hp(OdtStyleScope::MasterHeaderFooter);
            let mut tp = def.text_props.clone();
            if let Some(raw) = &tp.font_size_raw {
                tp.font_size_hp = resolve_font_size_hp(raw, base_hp);
            }
            let mut rpr = String::new();
            write_rpr_inner_xml(&mut rpr, &tp, None)?;
            if !rpr.is_empty() {
                let _ = write!(xml, "<w:rPr>{rpr}</w:rPr>");
            }
        }
        xml.push_str("</w:style>");
        Ok(())
    }

    fn write_table_normal_style(&self, xml: &mut String) -> Result<(), IoError> {
        xml.push_str(
            r#"<w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:uiPriority w:val="99"/><w:semiHidden/><w:unhideWhenUsed/>"#,
        );
        if let Some(def) = self.default_styles.get(&OdtStyleFamily::Table) {
            let mut tbl_pr = String::new();
            write_tbl_pr_inner_xml(&mut tbl_pr, &def.table_props)?;
            if !tbl_pr.is_empty() {
                let _ = write!(xml, "<w:tblPr>{tbl_pr}</w:tblPr>");
            }
        }
        xml.push_str("</w:style>");
        Ok(())
    }

    fn write_heading_style(
        &self,
        xml: &mut String,
        level: u8,
        style_id: &str,
        odf_def: Option<&OdtStyleDef>,
        emitted_ids: &BTreeMap<(OdtStyleFamily, String), String>,
    ) -> Result<(), IoError> {
        const FALLBACK: [(u32, i32); 6] = [
            (36, 240),
            (28, 200),
            (24, 160),
            (22, 120),
            (20, 100),
            (18, 80),
        ];
        let (def_sz, def_before) = FALLBACK[usize::from(level - 1)];
        let outline_lvl = level - 1;

        if let Some(def) = odf_def {
            return self.write_odt_style_entry(
                xml,
                OdtStyleFamily::Paragraph,
                style_id,
                def,
                emitted_ids,
                Some(outline_lvl),
            );
        }

        let _ = write!(
            xml,
            r#"<w:style w:type="paragraph" w:styleId="{style_id}"><w:name w:val="heading {level}"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:pPr><w:keepNext/><w:keepLines/><w:spacing w:before="{def_before}" w:after="80"/><w:outlineLvl w:val="{outline_lvl}"/></w:pPr><w:rPr><w:b/><w:bCs/><w:sz w:val="{def_sz}"/><w:szCs w:val="{def_sz}"/></w:rPr></w:style>"#
        );
        Ok(())
    }

    fn write_custom_named_styles(
        &self,
        xml: &mut String,
        emitted_ids: &BTreeMap<(OdtStyleFamily, String), String>,
    ) -> Result<(), IoError> {
        let mut sorted: BTreeMap<&str, (OdtStyleFamily, &OdtStyleDef)> = BTreeMap::new();
        for ((family, name), style_id) in emitted_ids {
            if matches!(
                style_id.as_str(),
                "Normal"
                    | "DefaultParagraphFont"
                    | "TableNormal"
                    | "NoList"
                    | "Heading1"
                    | "Heading2"
                    | "Heading3"
                    | "Heading4"
                    | "Heading5"
                    | "Heading6"
            ) {
                continue;
            }
            if *family == OdtStyleFamily::Text
                && BUILTIN_CHARACTER_STYLES
                    .iter()
                    .any(|(id, _)| *id == style_id.as_str())
            {
                continue;
            }
            if let Some(def) = self.named_styles.get(&(*family, name.clone())) {
                sorted.insert(style_id.as_str(), (*family, def));
            }
        }

        for (style_id, (family, def)) in sorted {
            let forced_outline = heading_level_from_style_id(style_id).map(|l| l - 1);
            self.write_odt_style_entry(xml, family, style_id, def, emitted_ids, forced_outline)?;
        }
        Ok(())
    }

    fn write_odt_style_entry(
        &self,
        xml: &mut String,
        family: OdtStyleFamily,
        style_id: &str,
        def: &OdtStyleDef,
        emitted_ids: &BTreeMap<(OdtStyleFamily, String), String>,
        forced_outline: Option<u8>,
    ) -> Result<(), IoError> {
        let wml_type = match family {
            OdtStyleFamily::Paragraph => "paragraph",
            OdtStyleFamily::Text => "character",
            OdtStyleFamily::Table => "table",
            _ => return Ok(()),
        };
        let esc_id = escape_xml_attr(style_id)?;
        let display_raw = def.display_name.as_deref().unwrap_or_else(|| &def.name);
        let display_name = canonical_ooxml_display_name(style_id, display_raw);
        let esc_name = escape_xml_attr(&display_name)?;

        let _ = write!(
            xml,
            r#"<w:style w:type="{wml_type}" w:styleId="{esc_id}"><w:name w:val="{esc_name}"/>"#
        );

        let based_on = def
            .parent_style_name
            .as_deref()
            .and_then(|p| emitted_ids.get(&(family, p.to_owned())))
            .map(String::as_str)
            .filter(|p| *p != style_id && !self.would_cycle(family, style_id, p, emitted_ids))
            .or_else(|| match family {
                OdtStyleFamily::Paragraph if style_id.starts_with("Heading") => Some("Normal"),
                OdtStyleFamily::Text if style_id != "DefaultParagraphFont" => {
                    Some("DefaultParagraphFont")
                }
                _ => None,
            });
        if let Some(parent_id) = based_on {
            let esc_parent = escape_xml_attr(parent_id)?;
            let _ = write!(xml, r#"<w:basedOn w:val="{esc_parent}"/>"#);
        }

        if family == OdtStyleFamily::Paragraph
            && let Some(next_name) = def.next_style_name.as_deref()
            && let Some(next_id) =
                emitted_ids.get(&(OdtStyleFamily::Paragraph, next_name.to_owned()))
        {
            let esc_next = escape_xml_attr(next_id)?;
            let _ = write!(xml, r#"<w:next w:val="{esc_next}"/>"#);
        }

        if style_id.starts_with("Heading")
            || matches!(style_id, "Title" | "Subtitle" | "Quote" | "BodyText")
        {
            xml.push_str("<w:qFormat/>");
        }

        if family == OdtStyleFamily::Paragraph {
            let mut pp = def.para_props.clone();
            pp.drop_cap = None;
            if pp.outline_lvl.is_none() {
                pp.outline_lvl = forced_outline;
            }
            let mut ppr_xml = String::new();
            write_ppr_inner_xml(&mut ppr_xml, &pp, None, None)?;
            if !ppr_xml.is_empty() {
                let _ = write!(xml, "<w:pPr>{ppr_xml}</w:pPr>");
            }
        }

        if matches!(family, OdtStyleFamily::Paragraph | OdtStyleFamily::Text) {
            let resolved_tp = self.resolve_named_style_text_props(family, def);
            let mut rpr_xml = String::new();
            write_rpr_inner_xml(&mut rpr_xml, &resolved_tp, None)?;
            if !rpr_xml.is_empty() {
                let _ = write!(xml, "<w:rPr>{rpr_xml}</w:rPr>");
            }
        }

        if family == OdtStyleFamily::Table {
            let mut tbl_pr = String::new();
            write_tbl_pr_inner_xml(&mut tbl_pr, &def.table_props)?;
            if !tbl_pr.is_empty() {
                let _ = write!(xml, "<w:tblPr>{tbl_pr}</w:tblPr>");
            }
        }

        xml.push_str("</w:style>");
        Ok(())
    }

    fn resolve_named_style_text_props(
        &self,
        family: OdtStyleFamily,
        def: &OdtStyleDef,
    ) -> OdtTextProps {
        let mut tp = def.text_props.clone();
        if let Some(raw) = &tp.font_size_raw {
            let base_hp = self.parent_font_size_hp(family, def.parent_style_name.as_deref());
            tp.font_size_hp = resolve_font_size_hp(raw, base_hp);
        }
        if let Some(raw_cs) = &tp.font_size_cs_raw {
            let base_hp = self.parent_font_size_hp(family, def.parent_style_name.as_deref());
            tp.font_size_cs_hp = resolve_font_size_hp(raw_cs, base_hp);
        }
        tp
    }

    fn parent_font_size_hp(&self, family: OdtStyleFamily, parent_name: Option<&str>) -> u32 {
        let base_default = self.default_paragraph_font_size_hp(OdtStyleScope::MasterHeaderFooter);
        let Some(name) = parent_name else {
            return base_default;
        };
        let chain = self.collect_style_chain(OdtStyleScope::MasterHeaderFooter, family, name);
        let mut acc = base_default;
        for node in chain {
            if let Some(raw) = &node.text_props.font_size_raw
                && let Some(hp) = resolve_font_size_hp(raw, acc)
            {
                acc = hp;
            }
        }
        acc
    }

    fn would_cycle(
        &self,
        family: OdtStyleFamily,
        child_id: &str,
        parent_id: &str,
        emitted_ids: &BTreeMap<(OdtStyleFamily, String), String>,
    ) -> bool {
        let mut seen = BTreeSet::new();
        seen.insert(child_id.to_owned());
        let mut cur = Some(parent_id.to_owned());
        while let Some(id) = cur {
            if seen.len() >= MAX_STYLE_CHAIN_DEPTH || !seen.insert(id.clone()) {
                return true;
            }
            cur = self
                .find_named_by_ooxml_id(family, &id)
                .and_then(|d| d.parent_style_name.as_deref())
                .and_then(|p| emitted_ids.get(&(family, p.to_owned())))
                .cloned();
        }
        false
    }
}

/// Serializes inner elements of `<w:pPr>` in strict ECMA-376 `CT_PPr` order.
///
/// # Errors
///
/// Returns [`IoError::Store`] on invalid XML 1.0 text in attributes.
pub fn write_ppr_inner_xml(
    out: &mut String,
    props: &OdtParaProps,
    p_style: Option<&str>,
    num_pr: Option<(u32, u8)>,
) -> Result<(), IoError> {
    if let Some(style_id) = p_style.filter(|s| !s.is_empty()) {
        let esc = escape_xml_attr(style_id)?;
        let _ = write!(out, r#"<w:pStyle w:val="{esc}"/>"#);
    }
    write_on_off_wml(out, "keepNext", props.keep_next);
    write_on_off_wml(out, "keepLines", props.keep_lines);
    write_on_off_wml(out, "pageBreakBefore", props.break_before_page);
    if let Some(dc) = &props.drop_cap {
        write_frame_pr_xml(out, dc);
    }
    if let Some(widow_ctrl) = effective_widow_control(props.widows, props.orphans) {
        write_on_off_wml(out, "widowControl", Some(widow_ctrl));
    }
    if let Some((num_id, ilvl)) = num_pr {
        let _ = write!(
            out,
            r#"<w:numPr><w:ilvl w:val="{ilvl}"/><w:numId w:val="{num_id}"/></w:numPr>"#
        );
    }
    write_on_off_wml(out, "suppressLineNumbers", props.suppress_line_numbers);
    write_borders_xml(out, "pBdr", &props.borders)?;
    write_shading_xml(out, props.shading_hex.as_deref());
    if let Some(tabs) = &props.tab_stops
        && !tabs.is_empty()
    {
        write_tabs_xml(out, tabs);
    }
    write_on_off_wml(out, "suppressAutoHyphens", props.hyphenate.map(|h| !h));
    write_on_off_wml(out, "bidi", props.bidi_rtl);
    write_para_spacing_xml(out, props);
    write_para_ind_xml(out, props);
    if let Some(jc) = props.align {
        let _ = write!(out, r#"<w:jc w:val="{jc}"/>"#);
    }
    if let Some(lvl) = props.outline_lvl {
        let _ = write!(out, r#"<w:outlineLvl w:val="{lvl}"/>"#);
    }
    Ok(())
}

fn write_frame_pr_xml(out: &mut String, dc: &OdtDropCap) {
    let mode = match dc.mode {
        OdtDropCapMode::Dropped => "drop",
        OdtDropCapMode::InMargin => "margin",
    };
    let lines = dc
        .lines
        .clamp(DropCapSpec::MIN_LINES, DropCapSpec::MAX_LINES);
    let hspace = dc.distance_twips.clamp(0, DropCapSpec::MAX_DISTANCE_TWIPS);
    let _ = write!(
        out,
        r#"<w:framePr w:dropCap="{mode}" w:lines="{lines}" w:hSpace="{hspace}" w:wrap="around" w:vAnchor="text" w:hAnchor="text"/>"#
    );
}

/// Serializes `<w:pgBorders>` in canonical `CT_SectPr` format when any visible edge exists.
///
/// # Errors
///
/// Returns [`IoError::Store`] on invalid XML attributes.
pub fn write_pg_borders_xml(out: &mut String, borders: &OdtBorders) -> Result<(), IoError> {
    if !borders.has_visible_border() {
        return Ok(());
    }
    out.push_str(r#"<w:pgBorders w:zOrder="front" w:display="allPages" w:offsetFrom="page">"#);
    for (edge, spec_opt, space) in [
        ("top", &borders.top, borders.space_top_pt),
        ("left", &borders.left, borders.space_left_pt),
        ("bottom", &borders.bottom, borders.space_bottom_pt),
        ("right", &borders.right, borders.space_right_pt),
    ] {
        if let Some(spec) = spec_opt
            && spec.val != "none"
        {
            let esc_col = escape_xml_attr(&spec.color)?;
            let sz = spec.sz_eighths_pt.clamp(1, 255);
            let sp = space.unwrap_or(0).min(31);
            let _ = write!(
                out,
                r#"<w:{edge} w:val="{}" w:sz="{sz}" w:space="{sp}" w:color="{esc_col}"/>"#,
                spec.val
            );
        }
    }
    out.push_str("</w:pgBorders>");
    Ok(())
}

/// Serializes inner elements of `<w:rPr>` in strict ECMA-376 `CT_RPr` order.
///
/// # Errors
///
/// Returns [`IoError::Store`] on invalid XML 1.0 text in font/language strings.
pub fn write_rpr_inner_xml(
    out: &mut String,
    props: &OdtTextProps,
    r_style: Option<&str>,
) -> Result<(), IoError> {
    if let Some(style_id) = r_style.filter(|s| !s.is_empty()) {
        let esc = escape_xml_attr(style_id)?;
        let _ = write!(out, r#"<w:rStyle w:val="{esc}"/>"#);
    }
    write_rfonts_xml(out, props)?;
    write_on_off_wml(out, "b", props.bold);
    write_on_off_wml(out, "bCs", props.bold_cs.or(props.bold));
    write_on_off_wml(out, "i", props.italic);
    write_on_off_wml(out, "iCs", props.italic_cs.or(props.italic));
    write_on_off_wml(out, "caps", props.all_caps);
    write_on_off_wml(out, "smallCaps", props.small_caps);
    match props.strike {
        Some(OdtStrike::None) => {
            out.push_str(r#"<w:strike w:val="0"/><w:dstrike w:val="0"/>"#);
        }
        Some(OdtStrike::Single) => out.push_str("<w:strike/>"),
        Some(OdtStrike::Double) => out.push_str("<w:dstrike/>"),
        None => {}
    }
    write_on_off_wml(out, "vanish", props.vanish);
    if let Some(color) = props.color.as_deref() {
        let esc = escape_xml_attr(color)?;
        let _ = write!(out, r#"<w:color w:val="{esc}"/>"#);
    }
    if let Some(sp) = props.letter_spacing_twips {
        let _ = write!(out, r#"<w:spacing w:val="{sp}"/>"#);
    }
    if let Some(sz) = props.font_size_hp {
        let sz_cs = props.font_size_cs_hp.unwrap_or(sz);
        let _ = write!(out, r#"<w:sz w:val="{sz}"/><w:szCs w:val="{sz_cs}"/>"#);
    } else if let Some(sz_cs) = props.font_size_cs_hp {
        let _ = write!(out, r#"<w:szCs w:val="{sz_cs}"/>"#);
    }
    if let Some(OdtTextBg::Highlight(name)) = &props.highlight_or_bg {
        let _ = write!(out, r#"<w:highlight w:val="{name}"/>"#);
    } else if let Some(OdtTextBg::None) = &props.highlight_or_bg {
        out.push_str(r#"<w:highlight w:val="none"/>"#);
    }
    if let Some(ul) = &props.underline {
        let val = odf_underline_to_ooxml(
            Some(ul.spec.style),
            ul.spec.line_type,
            ul.spec.width,
            ul.spec.skip_whitespace.then_some("skip-white-space"),
        );
        if let Some(color) = ul.color_hex.as_deref()
            && val != "none"
        {
            let _ = write!(out, r#"<w:u w:val="{val}" w:color="{color}"/>"#);
        } else {
            let _ = write!(out, r#"<w:u w:val="{val}"/>"#);
        }
    }
    if let Some(OdtTextBg::Shading(fill)) = &props.highlight_or_bg {
        let _ = write!(
            out,
            r#"<w:shd w:val="clear" w:color="auto" w:fill="{fill}"/>"#
        );
    }
    if let Some(va) = props.vert_align {
        let tok = match va {
            OdtVertAlign::Baseline => "baseline",
            OdtVertAlign::Superscript => "superscript",
            OdtVertAlign::Subscript => "subscript",
        };
        let _ = write!(out, r#"<w:vertAlign w:val="{tok}"/>"#);
    }
    write_lang_xml(out, props)?;
    Ok(())
}

/// Serializes inner `<w:tblPr>` properties in `CT_TblPrBase` order.
///
/// # Errors
///
/// Returns [`IoError::Store`] on invalid XML 1.0 text.
pub fn write_tbl_pr_inner_xml(out: &mut String, props: &OdtTableProps) -> Result<(), IoError> {
    if let Some(w) = props.width_twips {
        let clamped = w.max(0);
        let _ = write!(out, r#"<w:tblW w:w="{clamped}" w:type="dxa"/>"#);
    } else if let Some(pct) = props.rel_width_pct_50 {
        let _ = write!(out, r#"<w:tblW w:w="{pct}" w:type="pct"/>"#);
    }
    if let Some(jc) = props.align {
        let _ = write!(out, r#"<w:jc w:val="{jc}"/>"#);
    }
    if let Some(ind) = props.margin_left_twips {
        let _ = write!(out, r#"<w:tblInd w:w="{ind}" w:type="dxa"/>"#);
    }
    write_borders_xml(out, "tblBorders", &props.borders)?;
    write_shading_xml(out, props.shading_hex.as_deref());
    Ok(())
}

/// Serializes `<w:pBdr>`, `<w:tblBorders>`, or `<w:tcBorders>` when any border edge is present.
///
/// # Errors
///
/// Returns [`IoError::Store`] on invalid XML attributes.
pub fn write_borders_xml(
    out: &mut String,
    container_local: &str,
    borders: &OdtBorders,
) -> Result<(), IoError> {
    if borders.top.is_none()
        && borders.left.is_none()
        && borders.bottom.is_none()
        && borders.right.is_none()
    {
        return Ok(());
    }
    let _ = write!(out, "<w:{container_local}>");
    for (edge, spec_opt, space) in [
        ("top", &borders.top, borders.space_top_pt),
        ("left", &borders.left, borders.space_left_pt),
        ("bottom", &borders.bottom, borders.space_bottom_pt),
        ("right", &borders.right, borders.space_right_pt),
    ] {
        if let Some(spec) = spec_opt {
            let esc_col = escape_xml_attr(&spec.color)?;
            if spec.val == "none" {
                let _ = write!(out, r#"<w:{edge} w:val="none"/>"#);
            } else {
                let sp = space.unwrap_or(0);
                let _ = write!(
                    out,
                    r#"<w:{edge} w:val="{}" w:sz="{}" w:space="{sp}" w:color="{esc_col}"/>"#,
                    spec.val, spec.sz_eighths_pt
                );
            }
        }
    }
    let _ = write!(out, "</w:{container_local}>");
    Ok(())
}

fn write_rfonts_xml(out: &mut String, props: &OdtTextProps) -> Result<(), IoError> {
    if props.font_family.is_none()
        && props.font_family_ea.is_none()
        && props.font_family_cs.is_none()
    {
        return Ok(());
    }
    out.push_str("<w:rFonts");
    if let Some(latin) = props.font_family.as_deref() {
        let esc = escape_xml_attr(latin)?;
        let _ = write!(out, r#" w:ascii="{esc}" w:hAnsi="{esc}""#);
    }
    if let Some(ea) = props.font_family_ea.as_deref() {
        let esc = escape_xml_attr(ea)?;
        let _ = write!(out, r#" w:eastAsia="{esc}""#);
    }
    if let Some(cs) = props.font_family_cs.as_deref() {
        let esc = escape_xml_attr(cs)?;
        let _ = write!(out, r#" w:cs="{esc}""#);
    }
    out.push_str("/>");
    Ok(())
}

fn write_lang_xml(out: &mut String, props: &OdtTextProps) -> Result<(), IoError> {
    if props.language.is_none() && props.language_ea.is_none() && props.language_cs.is_none() {
        return Ok(());
    }
    out.push_str("<w:lang");
    if let Some(val) = props.language.as_deref() {
        let esc = escape_xml_attr(val)?;
        let _ = write!(out, r#" w:val="{esc}""#);
    }
    if let Some(ea) = props.language_ea.as_deref() {
        let esc = escape_xml_attr(ea)?;
        let _ = write!(out, r#" w:eastAsia="{esc}""#);
    }
    if let Some(cs) = props.language_cs.as_deref() {
        let esc = escape_xml_attr(cs)?;
        let _ = write!(out, r#" w:bidi="{esc}""#);
    }
    out.push_str("/>");
    Ok(())
}

fn write_on_off_wml(out: &mut String, local: &str, val: Option<bool>) {
    match val {
        Some(true) => {
            let _ = write!(out, "<w:{local}/>");
        }
        Some(false) => {
            let _ = write!(out, r#"<w:{local} w:val="0"/>"#);
        }
        None => {}
    }
}

fn write_shading_xml(out: &mut String, shading_hex: Option<&str>) {
    match shading_hex {
        Some("nil") => out.push_str(r#"<w:shd w:val="nil"/>"#),
        Some("auto") => {}
        Some(hex) => {
            let _ = write!(
                out,
                r#"<w:shd w:val="clear" w:color="auto" w:fill="{hex}"/>"#
            );
        }
        None => {}
    }
}

fn write_tabs_xml(out: &mut String, tabs: &[OdtTabStop]) {
    out.push_str("<w:tabs>");
    for tab in tabs {
        if let Some(leader) = tab.leader {
            let _ = write!(
                out,
                r#"<w:tab w:val="{}" w:leader="{leader}" w:pos="{}"/>"#,
                tab.align, tab.pos_twips
            );
        } else {
            let _ = write!(
                out,
                r#"<w:tab w:val="{}" w:pos="{}"/>"#,
                tab.align, tab.pos_twips
            );
        }
    }
    out.push_str("</w:tabs>");
}

fn write_para_spacing_xml(out: &mut String, props: &OdtParaProps) {
    if props.space_before_twips.is_none()
        && props.space_after_twips.is_none()
        && props.line_spacing.is_none()
    {
        return;
    }
    out.push_str("<w:spacing");
    if let Some(before) = props.space_before_twips {
        let _ = write!(out, r#" w:before="{}""#, before.max(0));
    }
    if let Some(after) = props.space_after_twips {
        let _ = write!(out, r#" w:after="{}""#, after.max(0));
    }
    if let Some(ls) = props.line_spacing {
        match ls {
            OdtLineSpacing::Auto(val) => {
                let _ = write!(out, r#" w:line="{val}" w:lineRule="auto""#);
            }
            OdtLineSpacing::ExactTwips(tw) => {
                let _ = write!(out, r#" w:line="{}" w:lineRule="exact""#, tw.max(1));
            }
            OdtLineSpacing::AtLeastTwips(tw) => {
                let _ = write!(out, r#" w:line="{}" w:lineRule="atLeast""#, tw.max(1));
            }
        }
    }
    out.push_str("/>");
}

fn write_para_ind_xml(out: &mut String, props: &OdtParaProps) {
    if props.indent_left_twips.is_none()
        && props.indent_right_twips.is_none()
        && props.first_line_twips.is_none()
    {
        return;
    }
    out.push_str("<w:ind");
    if let Some(left) = props.indent_left_twips {
        let _ = write!(out, r#" w:left="{left}""#);
    }
    if let Some(right) = props.indent_right_twips {
        let _ = write!(out, r#" w:right="{right}""#);
    }
    if let Some(first) = props.first_line_twips {
        if first < 0 {
            let _ = write!(out, r#" w:hanging="{}""#, first.saturating_neg());
        } else {
            let _ = write!(out, r#" w:firstLine="{first}""#);
        }
    }
    out.push_str("/>");
}

fn effective_widow_control(widows: Option<bool>, orphans: Option<bool>) -> Option<bool> {
    match (widows, orphans) {
        (Some(w), _) => Some(w),
        (None, Some(o)) => Some(o),
        (None, None) => None,
    }
}

fn write_default_bullet_abstract_num(xml: &mut String) {
    const BULLETS: [&str; 3] = ["\u{2022}", "o", "\u{25AA}"];
    xml.push_str(
        r#"<w:abstractNum w:abstractNumId="1"><w:multiLevelType w:val="hybridMultilevel"/>"#,
    );
    for lvl in 0..=MAX_LIST_LEVELS_OOXML {
        let left = (u32::from(lvl) + 1) * 720;
        let glyph = BULLETS[usize::from(lvl) % BULLETS.len()];
        let _ = write!(
            xml,
            r#"<w:lvl w:ilvl="{lvl}"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:suff w:val="tab"/><w:lvlText w:val="{glyph}"/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="{left}" w:hanging="360"/></w:pPr></w:lvl>"#
        );
    }
    xml.push_str("</w:abstractNum>");
}

fn write_default_decimal_abstract_num(xml: &mut String) {
    xml.push_str(
        r#"<w:abstractNum w:abstractNumId="2"><w:multiLevelType w:val="hybridMultilevel"/>"#,
    );
    for lvl in 0..=MAX_LIST_LEVELS_OOXML {
        let left = (u32::from(lvl) + 1) * 720;
        let placeholder = usize::from(lvl) + 1;
        let _ = write!(
            xml,
            r#"<w:lvl w:ilvl="{lvl}"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:suff w:val="tab"/><w:lvlText w:val="%{placeholder}."/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="{left}" w:hanging="360"/></w:pPr></w:lvl>"#
        );
    }
    xml.push_str("</w:abstractNum>");
}

fn write_odt_abstract_num(
    xml: &mut String,
    list_style: &OdtListStyle,
    abstract_num_id: u32,
) -> Result<(), IoError> {
    let _ = write!(
        xml,
        r#"<w:abstractNum w:abstractNumId="{abstract_num_id}"><w:multiLevelType w:val="multilevel"/>"#
    );
    for ilvl in 0..=MAX_LIST_LEVELS_OOXML {
        let lvl = list_style.levels.get(&ilvl).cloned().unwrap_or_else(|| {
            let fallback_fmt = list_style
                .levels
                .values()
                .next()
                .map_or("decimal", |first| first.num_fmt);
            OdtListLevel {
                level: ilvl,
                num_fmt: fallback_fmt,
                indent_left_twips: (i32::from(ilvl) + 1) * 720,
                ..OdtListLevel::default()
            }
        });
        let lvl_text = build_ooxml_lvl_text(&lvl);
        let esc_text = escape_xml_attr(&lvl_text)?;
        let _ = write!(
            xml,
            r#"<w:lvl w:ilvl="{ilvl}"><w:start w:val="{}"/><w:numFmt w:val="{}"/><w:suff w:val="{}"/><w:lvlText w:val="{esc_text}"/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="{}" w:hanging="{}"/></w:pPr>"#,
            lvl.start_value, lvl.num_fmt, lvl.suff, lvl.indent_left_twips, lvl.hanging_twips
        );
        if let Some(tp) = &lvl.text_props {
            let mut rpr = String::new();
            write_rpr_inner_xml(&mut rpr, tp, None)?;
            if !rpr.is_empty() {
                let _ = write!(xml, "<w:rPr>{rpr}</w:rPr>");
            }
        }
        xml.push_str("</w:lvl>");
    }
    xml.push_str("</w:abstractNum>");
    Ok(())
}

fn build_ooxml_lvl_text(lvl: &OdtListLevel) -> String {
    if lvl.num_fmt == "bullet" {
        return lvl.bullet_char.clone();
    }
    if lvl.num_fmt == "none" {
        return String::new();
    }
    let current = lvl.level.saturating_add(1);
    let count = lvl.display_levels.clamp(1, current);
    let start = current.saturating_sub(count).saturating_add(1);
    let mut placeholders = String::new();
    for idx in start..=current {
        if !placeholders.is_empty() {
            placeholders.push('.');
        }
        let _ = write!(placeholders, "%{idx}");
    }
    format!("{}{placeholders}{}", lvl.prefix, lvl.suffix)
}

fn merge_auto_text_delta(target: &mut OdtTextProps, overlay: &OdtTextProps, prev_hp: u32) {
    let mut resolved = overlay.clone();
    if let Some(raw) = &overlay.font_size_raw {
        resolved.font_size_hp = resolve_font_size_hp(raw, prev_hp);
    }
    if let Some(raw_cs) = &overlay.font_size_cs_raw {
        resolved.font_size_cs_hp = resolve_font_size_hp(raw_cs, prev_hp);
    }
    target.merge_from(&resolved, prev_hp);
}

fn resolve_font_size_hp(raw: &str, base_hp: u32) -> Option<u32> {
    resolve_odf_length_half_points(raw, base_hp).map(|hp| hp.clamp(2, 1440))
}

fn element_children(elem: &RawXmlElement) -> impl Iterator<Item = &RawXmlElement> {
    elem.children.iter().filter_map(|n| match n {
        RawXmlNode::Element(ce) => Some(ce),
        RawXmlNode::Text(_) => None,
    })
}

fn odf_attr<'a>(elem: &'a RawXmlElement, ns: &str, local: &str) -> Option<&'a str> {
    elem.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == local && a.namespace.as_str() == ns)
        .map(|a| a.value.as_ref())
}

fn push_style_warning(
    warnings: &mut Vec<ImportWarning>,
    part: Option<&str>,
    message: impl Into<String>,
) {
    if warnings.len() >= 256 {
        return;
    }
    warnings.push(ImportWarning {
        kind: ImportWarningKind::Repair,
        part: part.map(str::to_owned),
        message: message.into(),
    });
}

fn hyphenation_from_para(pp: &OdtParaProps) -> OdtHyphenationProps {
    OdtHyphenationProps {
        hyphenate: pp.hyphenate,
        remain_char_count: pp.hyphenation_remain_char_count,
        push_char_count: pp.hyphenation_push_char_count,
        ladder_count: pp.hyphenation_ladder_count,
    }
}

fn apply_hyphenation_attr(
    hyph: &mut OdtHyphenationProps,
    ns: &str,
    local: &str,
    val: &str,
    warnings: &mut Vec<ImportWarning>,
) -> bool {
    if ns != ODF_FO_NS {
        return false;
    }
    match local {
        "hyphenate" => {
            match val.trim() {
                "true" => hyph.hyphenate = Some(true),
                "false" => hyph.hyphenate = Some(false),
                other => push_style_warning(
                    warnings,
                    None,
                    format!("ignored invalid ODT fo:hyphenate value `{other}`"),
                ),
            }
            true
        }
        "hyphenation-remain-char-count" => {
            hyph.remain_char_count = parse_clamped_edge_chars(local, val, warnings);
            true
        }
        "hyphenation-push-char-count" => {
            hyph.push_char_count = parse_clamped_edge_chars(local, val, warnings);
            true
        }
        "hyphenation-ladder-count" => {
            hyph.ladder_count = parse_clamped_ladder_count(val, warnings);
            true
        }
        _ => false,
    }
}

fn parse_clamped_edge_chars(
    attr_name: &str,
    raw: &str,
    warnings: &mut Vec<ImportWarning>,
) -> Option<u8> {
    let min_v = i32::from(HyphenationSettings::MIN_EDGE_CHARS);
    let max_v = i32::from(HyphenationSettings::MAX_EDGE_CHARS);
    match raw.trim().parse::<i32>() {
        Ok(v) if (min_v..=max_v).contains(&v) => Some(v as u8),
        Ok(v) => {
            let clamped = v.clamp(min_v, max_v) as u8;
            push_style_warning(
                warnings,
                None,
                format!("clamped out-of-range ODT fo:{attr_name} `{v}` to `{clamped}`"),
            );
            Some(clamped)
        }
        Err(_) => {
            push_style_warning(
                warnings,
                None,
                format!("ignored non-numeric ODT fo:{attr_name} `{raw}`"),
            );
            None
        }
    }
}

fn parse_clamped_ladder_count(raw: &str, warnings: &mut Vec<ImportWarning>) -> Option<u16> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("no-limit") {
        return Some(0);
    }
    let max_v = i32::from(HyphenationSettings::MAX_CONSECUTIVE_LIMIT);
    match trimmed.parse::<i32>() {
        Ok(v) if (0..=max_v).contains(&v) => Some(v as u16),
        Ok(v) => {
            let clamped = v.clamp(0, max_v) as u16;
            push_style_warning(
                warnings,
                None,
                format!(
                    "clamped out-of-range ODT fo:hyphenation-ladder-count `{v}` to `{clamped}`"
                ),
            );
            Some(clamped)
        }
        Err(_) => {
            push_style_warning(
                warnings,
                None,
                format!("ignored invalid ODT fo:hyphenation-ladder-count `{raw}`"),
            );
            None
        }
    }
}

fn parse_text_props<F>(elem: &RawXmlElement, resolve_font: F) -> OdtTextProps
where
    F: Fn(&str) -> String,
{
    let mut unused_warnings = Vec::new();
    parse_text_props_with_hyph(elem, resolve_font, &mut unused_warnings).0
}

fn parse_text_props_with_hyph<F>(
    elem: &RawXmlElement,
    resolve_font: F,
    warnings: &mut Vec<ImportWarning>,
) -> (OdtTextProps, OdtHyphenationProps)
where
    F: Fn(&str) -> String,
{
    let mut tp = OdtTextProps::default();
    let mut hyph = OdtHyphenationProps::default();
    let mut lang_w = None;
    let mut country_w = None;
    let mut lang_ea = None;
    let mut country_ea = None;
    let mut lang_cs = None;
    let mut country_cs = None;
    let mut ul_style = None;
    let mut ul_type = None;
    let mut ul_width = None;
    let mut ul_mode = None;
    let mut ul_color = None;
    let mut lt_style = None;
    let mut lt_type = None;

    for attr in &elem.attributes {
        let ns = attr.namespace.as_str();
        let local = attr.local_name.as_ref();
        let val = attr.value.as_ref();
        match (ns, local) {
            (ODF_STYLE_NS, "font-name") => {
                tp.font_name = Some(val.to_owned());
                tp.font_family = Some(resolve_font(val));
            }
            (ODF_FO_NS, "font-family") if tp.font_family.is_none() => {
                let cleaned = clean_font_family(val);
                if !cleaned.is_empty() {
                    tp.font_family = Some(cleaned);
                }
            }
            (ODF_STYLE_NS, "font-name-asian") => tp.font_family_ea = Some(resolve_font(val)),
            (ODF_STYLE_NS, "font-family-asian") if tp.font_family_ea.is_none() => {
                let cleaned = clean_font_family(val);
                if !cleaned.is_empty() {
                    tp.font_family_ea = Some(cleaned);
                }
            }
            (ODF_STYLE_NS, "font-name-complex") => tp.font_family_cs = Some(resolve_font(val)),
            (ODF_STYLE_NS, "font-family-complex") if tp.font_family_cs.is_none() => {
                let cleaned = clean_font_family(val);
                if !cleaned.is_empty() {
                    tp.font_family_cs = Some(cleaned);
                }
            }
            (ODF_FO_NS, "font-size") => {
                tp.font_size_raw = Some(val.to_owned());
                tp.font_size_hp = parse_odf_length_half_points(val).map(|hp| hp.clamp(2, 1440));
            }
            (ODF_STYLE_NS, "font-size-complex") => {
                tp.font_size_cs_raw = Some(val.to_owned());
                tp.font_size_cs_hp = parse_odf_length_half_points(val).map(|hp| hp.clamp(2, 1440));
            }
            (ODF_FO_NS, "font-weight") => tp.bold = parse_odf_font_weight(val),
            (ODF_STYLE_NS, "font-weight-complex") => tp.bold_cs = parse_odf_font_weight(val),
            (ODF_FO_NS, "font-style") => tp.italic = parse_odf_font_style(val),
            (ODF_STYLE_NS, "font-style-complex") => tp.italic_cs = parse_odf_font_style(val),
            (ODF_STYLE_NS, "text-underline-style") => ul_style = Some(val),
            (ODF_STYLE_NS, "text-underline-type") => ul_type = Some(val),
            (ODF_STYLE_NS, "text-underline-width") => ul_width = Some(val),
            (ODF_STYLE_NS, "text-underline-mode") => ul_mode = Some(val),
            (ODF_STYLE_NS, "text-underline-color") => ul_color = Some(val),
            (ODF_STYLE_NS, "text-line-through-style") => lt_style = Some(val),
            (ODF_STYLE_NS, "text-line-through-type") => lt_type = Some(val),
            (ODF_STYLE_NS, "text-position") => tp.vert_align = parse_odf_text_position(val),
            (ODF_FO_NS, "color") => tp.color = odf_color_to_ooxml(val),
            (ODF_FO_NS, "background-color") => tp.highlight_or_bg = parse_odf_text_bg(val),
            (ODF_FO_NS, "text-transform") => {
                tp.all_caps = match val.trim() {
                    "uppercase" => Some(true),
                    "none" => Some(false),
                    _ => None,
                };
            }
            (ODF_FO_NS, "font-variant") => {
                tp.small_caps = match val.trim() {
                    "small-caps" => Some(true),
                    "normal" => Some(false),
                    _ => None,
                };
            }
            (ODF_FO_NS, "letter-spacing") => {
                tp.letter_spacing_twips = if val.trim().eq_ignore_ascii_case("normal") {
                    Some(0)
                } else {
                    parse_odf_length_twips(val)
                };
            }
            (ODF_FO_NS, "language") => lang_w = Some(val),
            (ODF_FO_NS, "country") => country_w = Some(val),
            (ODF_STYLE_NS, "language-asian") => lang_ea = Some(val),
            (ODF_STYLE_NS, "country-asian") => country_ea = Some(val),
            (ODF_STYLE_NS, "language-complex") => lang_cs = Some(val),
            (ODF_STYLE_NS, "country-complex") => country_cs = Some(val),
            (ODF_TEXT_NS, "display") => {
                tp.vanish = match val.trim() {
                    "none" => Some(true),
                    "true" | "condition" => Some(false),
                    _ => None,
                };
            }
            _ => {
                let _ = apply_hyphenation_attr(&mut hyph, ns, local, val, warnings);
            }
        }
    }

    if let Some(style) = ul_style {
        let color_hex = ul_color
            .filter(|c| !c.trim().eq_ignore_ascii_case("font-color"))
            .and_then(odf_color_to_ooxml)
            .filter(|c| c != "auto");
        let wml = odf_underline_to_ooxml(Some(style), ul_type, ul_width, ul_mode);
        tp.underline = Some(OdtUnderline {
            spec: crate::odt::units::ooxml_underline_to_odf(wml),
            color_hex,
        });
    }
    if let Some(style) = lt_style {
        tp.strike = if style.trim().eq_ignore_ascii_case("none") {
            Some(OdtStrike::None)
        } else if lt_type.is_some_and(|t| t.trim().eq_ignore_ascii_case("double")) {
            Some(OdtStrike::Double)
        } else {
            Some(OdtStrike::Single)
        };
    }

    tp.language = build_bcp47_tag(lang_w, country_w);
    tp.language_ea = build_bcp47_tag(lang_ea, country_ea);
    tp.language_cs = build_bcp47_tag(lang_cs, country_cs);
    (tp, hyph)
}

fn parse_para_props(elem: &RawXmlElement, warnings: &mut Vec<ImportWarning>) -> OdtParaProps {
    let mut pp = OdtParaProps::default();
    let mut hyph = OdtHyphenationProps::default();
    let mut margin_all = None;
    let mut raw_line_height = None;
    let mut raw_line_at_least = None;
    let mut raw_line_spacing = None;

    for attr in &elem.attributes {
        let ns = attr.namespace.as_str();
        let local = attr.local_name.as_ref();
        let val = attr.value.as_ref();
        if apply_hyphenation_attr(&mut hyph, ns, local, val, warnings) {
            continue;
        }
        apply_para_attr(
            &mut pp,
            attr,
            &mut margin_all,
            &mut raw_line_height,
            &mut raw_line_at_least,
            &mut raw_line_spacing,
            warnings,
        );
    }
    pp.apply_hyphenation(&hyph);

    if let Some(all_twips) = margin_all {
        pp.space_before_twips.get_or_insert(all_twips);
        pp.space_after_twips.get_or_insert(all_twips);
        pp.indent_left_twips.get_or_insert(all_twips);
        pp.indent_right_twips.get_or_insert(all_twips);
    }
    pp.line_spacing = resolve_odf_line_spacing(
        raw_line_height.as_deref(),
        raw_line_at_least.as_deref(),
        raw_line_spacing.as_deref(),
    );

    for child in element_children(elem) {
        if child.namespace.as_str() != ODF_STYLE_NS {
            continue;
        }
        match child.local_name.as_ref() {
            "tab-stops" => pp.tab_stops = Some(parse_tab_stops(child)),
            "drop-cap" => pp.drop_cap = parse_drop_cap(child, warnings),
            _ => {}
        }
    }
    pp
}

fn parse_drop_cap(elem: &RawXmlElement, warnings: &mut Vec<ImportWarning>) -> Option<OdtDropCap> {
    let lines = parse_drop_cap_lines(odf_attr(elem, ODF_STYLE_NS, "lines"), warnings);
    let (char_count, whole_word) =
        parse_drop_cap_length(odf_attr(elem, ODF_STYLE_NS, "length"), warnings);
    let distance_twips =
        parse_drop_cap_distance(odf_attr(elem, ODF_STYLE_NS, "distance"), warnings);
    let style_name = odf_attr(elem, ODF_STYLE_NS, "style-name")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    Some(OdtDropCap {
        mode: OdtDropCapMode::Dropped,
        lines,
        char_count,
        whole_word,
        distance_twips,
        style_name,
        font_family: None,
    })
}

fn parse_drop_cap_lines(raw: Option<&str>, warnings: &mut Vec<ImportWarning>) -> u8 {
    let Some(val) = raw else {
        return DropCapSpec::DEFAULT_LINES;
    };
    let min_v = i32::from(DropCapSpec::MIN_LINES);
    let max_v = i32::from(DropCapSpec::MAX_LINES);
    match val.trim().parse::<i32>() {
        Ok(v) if (min_v..=max_v).contains(&v) => v as u8,
        Ok(v) => {
            let clamped = v.clamp(min_v, max_v) as u8;
            push_style_warning(
                warnings,
                None,
                format!("clamped out-of-range ODT style:lines `{v}` to `{clamped}`"),
            );
            clamped
        }
        Err(_) => {
            push_style_warning(
                warnings,
                None,
                format!("ignored non-numeric ODT style:lines `{val}`"),
            );
            DropCapSpec::DEFAULT_LINES
        }
    }
}

fn parse_drop_cap_length(raw: Option<&str>, warnings: &mut Vec<ImportWarning>) -> (u8, bool) {
    let Some(val) = raw else {
        return (DropCapSpec::MIN_CHARS, false);
    };
    let trimmed = val.trim();
    if trimmed.eq_ignore_ascii_case("word") {
        return (DropCapSpec::MIN_CHARS, true);
    }
    let min_v = i32::from(DropCapSpec::MIN_CHARS);
    let max_v = i32::from(DropCapSpec::MAX_CHARS);
    match trimmed.parse::<i32>() {
        Ok(v) if (min_v..=max_v).contains(&v) => (v as u8, false),
        Ok(v) => {
            let clamped = v.clamp(min_v, max_v) as u8;
            push_style_warning(
                warnings,
                None,
                format!("clamped out-of-range ODT style:length `{v}` to `{clamped}`"),
            );
            (clamped, false)
        }
        Err(_) => {
            push_style_warning(
                warnings,
                None,
                format!("ignored malformed ODT style:length `{val}`"),
            );
            (DropCapSpec::MIN_CHARS, false)
        }
    }
}

fn parse_drop_cap_distance(raw: Option<&str>, warnings: &mut Vec<ImportWarning>) -> i32 {
    let Some(val) = raw else {
        return 0;
    };
    match parse_odf_length_twips(val) {
        Some(tw) if (0..=DropCapSpec::MAX_DISTANCE_TWIPS).contains(&tw) => tw,
        Some(tw) => {
            let clamped = tw.clamp(0, DropCapSpec::MAX_DISTANCE_TWIPS);
            push_style_warning(
                warnings,
                None,
                format!("clamped out-of-range ODT style:distance `{val}` to `{clamped}` twips"),
            );
            clamped
        }
        None => {
            push_style_warning(
                warnings,
                None,
                format!("ignored malformed ODT style:distance `{val}`"),
            );
            0
        }
    }
}

fn apply_para_attr(
    pp: &mut OdtParaProps,
    attr: &RawXmlAttr,
    margin_all: &mut Option<i32>,
    raw_line_height: &mut Option<String>,
    raw_line_at_least: &mut Option<String>,
    raw_line_spacing: &mut Option<String>,
    warnings: &mut Vec<ImportWarning>,
) {
    let ns = attr.namespace.as_str();
    let local = attr.local_name.as_ref();
    let val = attr.value.as_ref();
    match (ns, local) {
        (ODF_FO_NS, "text-align") => pp.align = odf_align_to_ooxml(val),
        (ODF_FO_NS, "line-height") => *raw_line_height = Some(val.to_owned()),
        (ODF_STYLE_NS, "line-height-at-least") => *raw_line_at_least = Some(val.to_owned()),
        (ODF_STYLE_NS, "line-spacing") => *raw_line_spacing = Some(val.to_owned()),
        (ODF_FO_NS, "margin") => *margin_all = parse_odf_length_twips(val),
        (ODF_FO_NS, "margin-top") => pp.space_before_twips = parse_odf_length_twips(val),
        (ODF_FO_NS, "margin-bottom") => pp.space_after_twips = parse_odf_length_twips(val),
        (ODF_FO_NS, "margin-left") => pp.indent_left_twips = parse_odf_length_twips(val),
        (ODF_FO_NS, "margin-right") => pp.indent_right_twips = parse_odf_length_twips(val),
        (ODF_FO_NS, "text-indent") => pp.first_line_twips = parse_odf_length_twips(val),
        (ODF_FO_NS, "background-color") => pp.shading_hex = parse_odf_shading_hex(val),
        (ODF_FO_NS, "keep-with-next") => pp.keep_next = parse_odf_keep(val),
        (ODF_FO_NS, "keep-together") => pp.keep_lines = parse_odf_keep(val),
        (ODF_FO_NS, "break-before") => pp.break_before_page = parse_odf_page_break(val),
        (ODF_FO_NS, "break-after") => pp.break_after_page = parse_odf_page_break(val),
        (ODF_FO_NS, "widows") => pp.widows = parse_odf_widow_orphan(val),
        (ODF_FO_NS, "orphans") => pp.orphans = parse_odf_widow_orphan(val),
        (ODF_STYLE_NS, "writing-mode") => pp.bidi_rtl = parse_odf_writing_mode_rtl(val),
        (ODF_STYLE_NS, "page-number") => {
            pp.page_number_start = val.trim().parse::<u32>().ok().filter(|n| *n >= 1);
        }
        (ODF_STYLE_NS, "tab-stop-distance") => {
            pp.default_tab_stop_twips = parse_odf_length_twips(val);
        }
        (ODF_TEXT_NS, "number-lines") => match val.trim() {
            "false" => pp.suppress_line_numbers = Some(true),
            "true" => pp.suppress_line_numbers = Some(false),
            other => push_style_warning(
                warnings,
                None,
                format!("ignored invalid ODT text:number-lines `{other}`"),
            ),
        },
        _ => apply_border_attr(&mut pp.borders, ns, local, val),
    }
}

fn parse_tab_stops(container: &RawXmlElement) -> Vec<OdtTabStop> {
    let mut tabs = Vec::new();
    for child in element_children(container) {
        if child.namespace.as_str() != ODF_STYLE_NS || child.local_name.as_ref() != "tab-stop" {
            continue;
        }
        let Some(pos) = odf_attr(child, ODF_STYLE_NS, "position").and_then(parse_odf_length_twips)
        else {
            continue;
        };
        let align = match odf_attr(child, ODF_STYLE_NS, "type").map(str::trim) {
            Some("center") => "center",
            Some("right") => "right",
            Some("char") => "decimal",
            _ => "left",
        };
        let leader = match odf_attr(child, ODF_STYLE_NS, "leader-style").map(str::trim) {
            Some("dotted") => Some("dot"),
            Some("dash") => Some("hyphen"),
            Some("solid") => Some("underscore"),
            Some("none") => Some("none"),
            _ => None,
        };
        tabs.push(OdtTabStop {
            pos_twips: pos,
            align,
            leader,
        });
    }
    tabs
}

fn parse_table_props(elem: &RawXmlElement) -> OdtTableProps {
    let mut tp = OdtTableProps::default();
    for attr in &elem.attributes {
        let ns = attr.namespace.as_str();
        let local = attr.local_name.as_ref();
        let val = attr.value.as_ref();
        match (ns, local) {
            (ODF_STYLE_NS, "width") => tp.width_twips = parse_odf_length_twips(val),
            (ODF_STYLE_NS, "rel-width") => {
                if let Some(crate::odt::units::OdfLength::Percent(pct)) = parse_odf_length(val)
                    && pct > 0.0
                    && pct <= 500.0
                {
                    tp.rel_width_pct_50 = Some((pct * 50.0).round() as u32);
                }
            }
            ("urn:oasis:names:tc:opendocument:xmlns:table:1.0", "align") => {
                tp.align = match val.trim() {
                    "center" => Some("center"),
                    "right" => Some("right"),
                    "left" | "margins" => Some("left"),
                    _ => None,
                };
            }
            (ODF_FO_NS, "margin-left") => tp.margin_left_twips = parse_odf_length_twips(val),
            (ODF_FO_NS, "background-color") => tp.shading_hex = parse_odf_shading_hex(val),
            (ODF_FO_NS, "break-before") => tp.break_before_page = parse_odf_page_break(val),
            (ODF_FO_NS, "break-after") => tp.break_after_page = parse_odf_page_break(val),
            _ => apply_border_attr(&mut tp.borders, ns, local, val),
        }
    }
    tp
}

fn parse_table_col_props(elem: &RawXmlElement) -> OdtTableColProps {
    let mut cp = OdtTableColProps::default();
    for attr in &elem.attributes {
        if attr.namespace.as_str() != ODF_STYLE_NS {
            continue;
        }
        match attr.local_name.as_ref() {
            "column-width" => cp.width_twips = parse_odf_length_twips(attr.value.as_ref()),
            "rel-column-width" => {
                let raw = attr.value.trim().trim_end_matches('*').trim();
                if let Ok(weight) = raw.parse::<f64>()
                    && weight.is_finite()
                    && weight > 0.0
                {
                    cp.rel_width = Some(weight);
                }
            }
            _ => {}
        }
    }
    cp
}

fn parse_table_row_props(elem: &RawXmlElement) -> OdtTableRowProps {
    let mut rp = OdtTableRowProps::default();
    for attr in &elem.attributes {
        let ns = attr.namespace.as_str();
        let local = attr.local_name.as_ref();
        let val = attr.value.as_ref();
        match (ns, local) {
            (ODF_STYLE_NS, "row-height") => {
                if let Some(tw) = parse_odf_length_twips(val) {
                    rp.height_twips = Some(tw.max(0));
                    rp.height_is_exact = true;
                }
            }
            (ODF_STYLE_NS, "min-row-height") if rp.height_twips.is_none() => {
                if let Some(tw) = parse_odf_length_twips(val) {
                    rp.height_twips = Some(tw.max(0));
                    rp.height_is_exact = false;
                }
            }
            (ODF_FO_NS, "keep-together") => rp.cant_split = parse_odf_keep(val),
            (ODF_FO_NS, "background-color") => rp.shading_hex = parse_odf_shading_hex(val),
            _ => {}
        }
    }
    rp
}

fn parse_table_cell_props(elem: &RawXmlElement) -> OdtTableCellProps {
    let mut cp = OdtTableCellProps::default();
    let mut pad_all = None;
    for attr in &elem.attributes {
        let ns = attr.namespace.as_str();
        let local = attr.local_name.as_ref();
        let val = attr.value.as_ref();
        match (ns, local) {
            (ODF_FO_NS, "padding") => pad_all = parse_odf_length_twips(val),
            (ODF_FO_NS, "padding-top") => cp.pad_top_twips = parse_odf_length_twips(val),
            (ODF_FO_NS, "padding-right") => cp.pad_right_twips = parse_odf_length_twips(val),
            (ODF_FO_NS, "padding-bottom") => cp.pad_bottom_twips = parse_odf_length_twips(val),
            (ODF_FO_NS, "padding-left") => cp.pad_left_twips = parse_odf_length_twips(val),
            (ODF_FO_NS, "background-color") => cp.shading_hex = parse_odf_shading_hex(val),
            (ODF_STYLE_NS, "vertical-align") => {
                cp.v_align = match val.trim() {
                    "top" => Some("top"),
                    "middle" => Some("center"),
                    "bottom" => Some("bottom"),
                    _ => None,
                };
            }
            (ODF_STYLE_NS, "writing-mode") => {
                if matches!(val.trim(), "tb-rl" | "tb") {
                    cp.text_direction = Some("tbRl");
                }
            }
            (ODF_LOEXT_NS, "writing-mode") => {
                if val.trim() == "bt-lr" {
                    cp.text_direction = Some("btLr");
                }
            }
            _ => apply_border_attr(&mut cp.borders, ns, local, val),
        }
    }
    if let Some(all) = pad_all {
        cp.pad_top_twips.get_or_insert(all);
        cp.pad_right_twips.get_or_insert(all);
        cp.pad_bottom_twips.get_or_insert(all);
        cp.pad_left_twips.get_or_insert(all);
    }
    cp
}

fn parse_graphic_props(elem: &RawXmlElement) -> (OdtGraphicProps, GraphicSetFlags) {
    let mut gp = OdtGraphicProps::default();
    let mut flags = GraphicSetFlags::default();
    for attr in &elem.attributes {
        let ns = attr.namespace.as_str();
        let local = attr.local_name.as_ref();
        let val = attr.value.as_ref();
        match (ns, local) {
            (ODF_STYLE_NS, "wrap") => {
                flags.wrap = true;
                gp.wrap = match val.trim() {
                    "none" => OdtGraphicWrap::TopAndBottom,
                    "run-through" => OdtGraphicWrap::None,
                    "left" => OdtGraphicWrap::SquareLeft,
                    "right" => OdtGraphicWrap::SquareRight,
                    "biggest" => OdtGraphicWrap::SquareLargest,
                    _ => OdtGraphicWrap::SquareBothSides,
                };
            }
            (ODF_STYLE_NS, "run-through") => {
                flags.behind_doc = true;
                gp.behind_doc = val.trim() == "background";
            }
            (ODF_STYLE_NS, "horizontal-pos") => {
                gp.horiz_pos = match val.trim() {
                    "left" => Some("left"),
                    "center" => Some("center"),
                    "right" => Some("right"),
                    "inside" => Some("inside"),
                    "outside" => Some("outside"),
                    _ => None,
                };
            }
            (ODF_STYLE_NS, "horizontal-rel") => {
                flags.horiz_rel = true;
                gp.horiz_rel = match val.trim() {
                    "page" => "page",
                    "page-content" => "margin",
                    "page-start-margin" => "leftMargin",
                    "page-end-margin" => "rightMargin",
                    "char" => "character",
                    _ => "column",
                };
            }
            (ODF_STYLE_NS, "vertical-pos") => {
                gp.vert_pos = match val.trim() {
                    "top" => Some("top"),
                    "middle" => Some("center"),
                    "bottom" => Some("bottom"),
                    _ => None,
                };
            }
            (ODF_STYLE_NS, "vertical-rel") => {
                flags.vert_rel = true;
                gp.vert_rel = match val.trim() {
                    "page" => "page",
                    "page-content" => "margin",
                    "line" | "char" => "line",
                    _ => "paragraph",
                };
            }
            (ODF_FO_NS, "margin-top") => {
                if let Some(emu) = parse_nonneg_emu(val) {
                    flags.dist_top = true;
                    gp.dist_top_emu = emu;
                }
            }
            (ODF_FO_NS, "margin-bottom") => {
                if let Some(emu) = parse_nonneg_emu(val) {
                    flags.dist_bottom = true;
                    gp.dist_bottom_emu = emu;
                }
            }
            (ODF_FO_NS, "margin-left") => {
                if let Some(emu) = parse_nonneg_emu(val) {
                    flags.dist_left = true;
                    gp.dist_left_emu = emu;
                }
            }
            (ODF_FO_NS, "margin-right") => {
                if let Some(emu) = parse_nonneg_emu(val) {
                    flags.dist_right = true;
                    gp.dist_right_emu = emu;
                }
            }
            (ODF_FO_NS, "clip") => gp.clip = Some(val.to_owned()),
            (ODF_DRAW_NS, "image-opacity") => {
                gp.opacity_amt = odf_opacity_to_ooxml_alpha_mod(val);
            }
            _ => {}
        }
    }
    (gp, flags)
}

fn parse_list_level_props(
    elem: &RawXmlElement,
    indent_left: &mut i32,
    hanging: &mut i32,
    suff: &mut &'static str,
) {
    if let Some(sb) = odf_attr(elem, ODF_TEXT_NS, "space-before").and_then(parse_odf_length_twips) {
        let label_w = odf_attr(elem, ODF_TEXT_NS, "min-label-width")
            .and_then(parse_odf_length_twips)
            .unwrap_or(360)
            .max(0);
        *indent_left = sb.saturating_add(label_w);
        *hanging = label_w;
    }
    for child in element_children(elem) {
        if child.namespace.as_str() == ODF_STYLE_NS
            && child.local_name.as_ref() == "list-level-label-alignment"
        {
            if let Some(ml) =
                odf_attr(child, ODF_FO_NS, "margin-left").and_then(parse_odf_length_twips)
            {
                *indent_left = ml;
            }
            if let Some(ti) =
                odf_attr(child, ODF_FO_NS, "text-indent").and_then(parse_odf_length_twips)
                && ti < 0
            {
                *hanging = ti.saturating_neg();
            }
            if let Some(followed) = odf_attr(child, ODF_TEXT_NS, "label-followed-by") {
                *suff = match followed.trim() {
                    "space" => "space",
                    "nothing" => "nothing",
                    _ => "tab",
                };
            }
        }
    }
}

fn parse_page_layout(
    elem: &RawXmlElement,
    warnings: &mut Vec<ImportWarning>,
) -> Option<OdtPageLayout> {
    let name = odf_attr(elem, ODF_STYLE_NS, "name")?.trim();
    if name.is_empty() {
        return None;
    }
    let mut pl = OdtPageLayout {
        name: name.to_owned(),
        ..OdtPageLayout::default()
    };
    let mut has_hdr = false;
    let mut has_ftr = false;
    let mut hdr_h = 0i32;
    let mut ftr_h = 0i32;

    for child in element_children(elem) {
        if child.namespace.as_str() != ODF_STYLE_NS {
            continue;
        }
        match child.local_name.as_ref() {
            "page-layout-properties" => parse_page_layout_props(child, &mut pl, warnings),
            "header-style" => {
                has_hdr = true;
                hdr_h = parse_hf_style_height(child);
            }
            "footer-style" => {
                has_ftr = true;
                ftr_h = parse_hf_style_height(child);
            }
            _ => {}
        }
    }
    if has_hdr {
        pl.header_dist_twips = (pl.margin_top_twips - hdr_h)
            .max(360)
            .min(pl.margin_top_twips);
    }
    if has_ftr {
        pl.footer_dist_twips = (pl.margin_bottom_twips - ftr_h)
            .max(360)
            .min(pl.margin_bottom_twips);
    }
    Some(pl)
}

fn parse_page_layout_props(
    elem: &RawXmlElement,
    pl: &mut OdtPageLayout,
    warnings: &mut Vec<ImportWarning>,
) {
    let mut margin_all = None;
    for attr in &elem.attributes {
        apply_page_layout_attr(attr, pl, &mut margin_all, warnings);
    }
    apply_fallback_page_margins(elem, pl, margin_all);
    if pl.width_twips > pl.height_twips {
        pl.landscape = true;
    }
    parse_page_layout_columns(elem, pl);
}

fn apply_page_layout_attr(
    attr: &RawXmlAttr,
    pl: &mut OdtPageLayout,
    margin_all: &mut Option<i32>,
    warnings: &mut Vec<ImportWarning>,
) {
    let ns = attr.namespace.as_str();
    let local = attr.local_name.as_ref();
    let val = attr.value.as_ref();
    match (ns, local) {
        (ODF_FO_NS, "page-width") => {
            if let Some(w) = parse_odf_length_twips(val) {
                pl.width_twips = w.clamp(1_440, 31_680);
            }
        }
        (ODF_FO_NS, "page-height") => {
            if let Some(h) = parse_odf_length_twips(val) {
                pl.height_twips = h.clamp(1_440, 31_680);
            }
        }
        (ODF_STYLE_NS, "print-orientation") => {
            pl.landscape = val.trim().eq_ignore_ascii_case("landscape");
        }
        (ODF_FO_NS, "margin") => *margin_all = parse_odf_length_twips(val).map(|m| m.max(0)),
        (ODF_FO_NS, "margin-top") => {
            if let Some(m) = parse_odf_length_twips(val) {
                pl.margin_top_twips = m.clamp(0, 15_840);
            }
        }
        (ODF_FO_NS, "margin-right") => {
            if let Some(m) = parse_odf_length_twips(val) {
                pl.margin_right_twips = m.clamp(0, 15_840);
            }
        }
        (ODF_FO_NS, "margin-bottom") => {
            if let Some(m) = parse_odf_length_twips(val) {
                pl.margin_bottom_twips = m.clamp(0, 15_840);
            }
        }
        (ODF_FO_NS, "margin-left") => {
            if let Some(m) = parse_odf_length_twips(val) {
                pl.margin_left_twips = m.clamp(0, 15_840);
            }
        }
        (ODF_STYLE_NS, "num-format") => pl.page_num_fmt = odf_num_format_to_ooxml(val),
        (ODF_STYLE_NS, "first-page-number") => {
            pl.first_page_number = val.trim().parse::<u32>().ok().filter(|n| *n >= 1);
        }
        (ODF_STYLE_NS, "writing-mode") => {
            pl.bidi_rtl = parse_odf_writing_mode_rtl(val).unwrap_or(false);
        }
        (ODF_FO_NS, "background-color") => match parse_color_token(val) {
            Some(OdfColor::Rgb([r, g, b])) => {
                pl.background_color = Some(format!("{r:02X}{g:02X}{b:02X}"));
            }
            Some(OdfColor::Transparent | OdfColor::Auto) => pl.background_color = None,
            None => {
                push_style_warning(
                    warnings,
                    Some("styles.xml"),
                    format!("ignored malformed ODT page fo:background-color `{val}`"),
                );
                pl.background_color = None;
            }
        },
        _ => {
            apply_page_layout_border_attr(&mut pl.borders, ns, local, val, warnings);
        }
    }
}

fn apply_page_layout_border_attr(
    borders: &mut OdtBorders,
    ns: &str,
    local: &str,
    val: &str,
    warnings: &mut Vec<ImportWarning>,
) {
    if ns != ODF_FO_NS {
        return;
    }
    if matches!(
        local,
        "border" | "border-top" | "border-left" | "border-bottom" | "border-right"
    ) && parse_odf_border(val).is_none()
    {
        push_style_warning(
            warnings,
            Some("styles.xml"),
            format!("ignored malformed ODT page fo:{local} `{val}`"),
        );
        return;
    }
    if matches!(
        local,
        "padding" | "padding-top" | "padding-left" | "padding-bottom" | "padding-right"
    ) && parse_odf_length_pt(val).is_none()
    {
        push_style_warning(
            warnings,
            Some("styles.xml"),
            format!("ignored malformed ODT page fo:{local} `{val}`"),
        );
        return;
    }
    apply_border_attr(borders, ns, local, val);
}

fn apply_fallback_page_margins(
    elem: &RawXmlElement,
    pl: &mut OdtPageLayout,
    margin_all: Option<i32>,
) {
    let Some(all) = margin_all else {
        return;
    };
    if odf_attr(elem, ODF_FO_NS, "margin-top").is_none() {
        pl.margin_top_twips = all;
    }
    if odf_attr(elem, ODF_FO_NS, "margin-right").is_none() {
        pl.margin_right_twips = all;
    }
    if odf_attr(elem, ODF_FO_NS, "margin-bottom").is_none() {
        pl.margin_bottom_twips = all;
    }
    if odf_attr(elem, ODF_FO_NS, "margin-left").is_none() {
        pl.margin_left_twips = all;
    }
}

fn parse_page_layout_columns(elem: &RawXmlElement, pl: &mut OdtPageLayout) {
    for child in element_children(elem) {
        if child.namespace.as_str() == ODF_STYLE_NS && child.local_name.as_ref() == "columns" {
            if let Some(cnt) = odf_attr(child, ODF_FO_NS, "column-count")
                .and_then(|v| v.trim().parse::<u16>().ok())
                .filter(|c| *c >= 1)
            {
                pl.col_count = cnt.min(45);
            }
            if let Some(gap) =
                odf_attr(child, ODF_FO_NS, "column-gap").and_then(parse_odf_length_twips)
            {
                pl.col_space_twips = gap.max(0);
            }
            pl.col_sep = element_children(child).any(|c| {
                c.namespace.as_str() == ODF_STYLE_NS && c.local_name.as_ref() == "column-sep"
            });
        }
    }
}

fn parse_hf_style_height(elem: &RawXmlElement) -> i32 {
    for child in element_children(elem) {
        if child.namespace.as_str() == ODF_STYLE_NS
            && child.local_name.as_ref() == "header-footer-properties"
        {
            let min_h = odf_attr(child, ODF_FO_NS, "min-height")
                .and_then(parse_odf_length_twips)
                .unwrap_or(0)
                .max(0);
            let gap = odf_attr(child, ODF_FO_NS, "margin-bottom")
                .or_else(|| odf_attr(child, ODF_FO_NS, "margin-top"))
                .and_then(parse_odf_length_twips)
                .unwrap_or(0)
                .max(0);
            return min_h.saturating_add(gap);
        }
    }
    0
}

fn parse_master_page(elem: &RawXmlElement) -> Option<OdtMasterPage> {
    let name = odf_attr(elem, ODF_STYLE_NS, "name")?.trim();
    if name.is_empty() {
        return None;
    }
    let page_layout_name = odf_attr(elem, ODF_STYLE_NS, "page-layout-name")
        .unwrap_or("")
        .to_owned();
    let next_style_name = odf_attr(elem, ODF_STYLE_NS, "next-style-name").map(str::to_owned);

    let mut mp = OdtMasterPage {
        name: name.to_owned(),
        page_layout_name,
        next_style_name,
        header: None,
        header_first: None,
        header_left: None,
        footer: None,
        footer_first: None,
        footer_left: None,
    };

    for child in element_children(elem) {
        let ns = child.namespace.as_str();
        if ns != ODF_STYLE_NS && ns != ODF_LOEXT_NS {
            continue;
        }
        if odf_attr(child, ODF_STYLE_NS, "display") == Some("false") {
            continue;
        }
        match child.local_name.as_ref() {
            "header" if ns == ODF_STYLE_NS => mp.header = Some(child.clone()),
            "header-first" => mp.header_first = Some(child.clone()),
            "header-left" if ns == ODF_STYLE_NS => mp.header_left = Some(child.clone()),
            "footer" if ns == ODF_STYLE_NS => mp.footer = Some(child.clone()),
            "footer-first" => mp.footer_first = Some(child.clone()),
            "footer-left" if ns == ODF_STYLE_NS => mp.footer_left = Some(child.clone()),
            _ => {}
        }
    }
    Some(mp)
}

fn apply_border_attr(borders: &mut OdtBorders, ns: &str, local: &str, val: &str) {
    if ns != ODF_FO_NS {
        return;
    }
    match local {
        "border" => {
            if let Some(spec) = parse_odf_border(val) {
                borders.top = Some(spec.clone());
                borders.left = Some(spec.clone());
                borders.bottom = Some(spec.clone());
                borders.right = Some(spec);
            }
        }
        "border-top" => borders.top = parse_odf_border(val),
        "border-left" => borders.left = parse_odf_border(val),
        "border-bottom" => borders.bottom = parse_odf_border(val),
        "border-right" => borders.right = parse_odf_border(val),
        "padding" => {
            if let Some(pt) = parse_odf_length_pt(val).map(|p| p.round().max(0.0) as u32) {
                borders.space_top_pt.get_or_insert(pt);
                borders.space_left_pt.get_or_insert(pt);
                borders.space_bottom_pt.get_or_insert(pt);
                borders.space_right_pt.get_or_insert(pt);
            }
        }
        "padding-top" => {
            borders.space_top_pt = parse_odf_length_pt(val).map(|p| p.round().max(0.0) as u32)
        }
        "padding-left" => {
            borders.space_left_pt = parse_odf_length_pt(val).map(|p| p.round().max(0.0) as u32)
        }
        "padding-bottom" => {
            borders.space_bottom_pt = parse_odf_length_pt(val).map(|p| p.round().max(0.0) as u32)
        }
        "padding-right" => {
            borders.space_right_pt = parse_odf_length_pt(val).map(|p| p.round().max(0.0) as u32)
        }
        _ => {}
    }
}

fn clean_font_family(raw: &str) -> String {
    let first = raw.split(',').next().unwrap_or("").trim();
    let unquoted = first.trim_matches(|c| c == '\'' || c == '"').trim();
    if is_valid_xml_text(unquoted) {
        unquoted.to_owned()
    } else {
        unquoted
            .chars()
            .filter(|&c| {
                matches!(
                    c as u32,
                    0x09 | 0x0A | 0x0D | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF
                )
            })
            .collect()
    }
}

fn parse_odf_font_weight(raw: &str) -> Option<bool> {
    let norm = raw.trim().to_ascii_lowercase();
    if norm == "bold" || norm == "bolder" {
        return Some(true);
    }
    if norm == "normal" || norm == "lighter" {
        return Some(false);
    }
    norm.parse::<u32>().ok().map(|w| w >= 600)
}

fn parse_odf_font_style(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "italic" | "oblique" => Some(true),
        "normal" => Some(false),
        _ => None,
    }
}

fn parse_odf_text_position(raw: &str) -> Option<OdtVertAlign> {
    let first = raw.split_whitespace().next()?.trim().to_ascii_lowercase();
    if first == "super" {
        return Some(OdtVertAlign::Superscript);
    }
    if first == "sub" {
        return Some(OdtVertAlign::Subscript);
    }
    if let Some(pct_str) = first.strip_suffix('%')
        && let Ok(pct) = pct_str.parse::<f64>()
        && pct.is_finite()
    {
        if pct.abs() < 1e-6 {
            return Some(OdtVertAlign::Baseline);
        }
        return Some(if pct > 0.0 {
            OdtVertAlign::Superscript
        } else {
            OdtVertAlign::Subscript
        });
    }
    None
}

fn parse_odf_text_bg(raw: &str) -> Option<OdtTextBg> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("transparent") || trimmed.eq_ignore_ascii_case("none") {
        return Some(OdtTextBg::None);
    }
    if let Some(hl) = rgb_hex_to_ooxml_highlight(trimmed) {
        return Some(OdtTextBg::Highlight(hl));
    }
    odf_color_to_ooxml(trimmed)
        .filter(|c| c != "auto")
        .map(OdtTextBg::Shading)
}

fn parse_odf_shading_hex(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("transparent") || trimmed.eq_ignore_ascii_case("none") {
        return Some("nil".to_owned());
    }
    odf_color_to_ooxml(trimmed).filter(|c| c != "auto")
}

fn parse_odf_keep(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "always" => Some(true),
        "auto" => Some(false),
        _ => None,
    }
}

fn parse_odf_page_break(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "page" => Some(true),
        "auto" => Some(false),
        _ => None,
    }
}

fn parse_odf_widow_orphan(raw: &str) -> Option<bool> {
    raw.trim().parse::<u32>().ok().map(|n| n >= 1)
}

fn parse_odf_writing_mode_rtl(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "rl-tb" | "rl" => Some(true),
        "lr-tb" | "lr" => Some(false),
        _ => None,
    }
}

fn build_bcp47_tag(lang: Option<&str>, country: Option<&str>) -> Option<String> {
    let l = lang
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "none")?;
    if let Some(c) = country
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "none")
    {
        Some(format!("{l}-{c}"))
    } else {
        Some(l.to_owned())
    }
}

fn resolve_odf_line_spacing(
    line_height: Option<&str>,
    line_at_least: Option<&str>,
    line_spacing: Option<&str>,
) -> Option<OdtLineSpacing> {
    if let Some(lh) = line_height {
        let trimmed = lh.trim();
        if trimmed.eq_ignore_ascii_case("normal") {
            return Some(OdtLineSpacing::Auto(240));
        }
        if let Some(crate::odt::units::OdfLength::Percent(pct)) = parse_odf_length(trimmed)
            && pct > 0.0
        {
            let lines_240 = (pct * 2.4).round().clamp(120.0, 2400.0) as u32;
            return Some(OdtLineSpacing::Auto(lines_240));
        }
        if let Some(tw) = parse_odf_length_twips(trimmed)
            && tw > 0
        {
            return Some(OdtLineSpacing::ExactTwips(tw));
        }
    }
    if let Some(min_lh) = line_at_least
        && let Some(tw) = parse_odf_length_twips(min_lh)
        && tw > 0
    {
        return Some(OdtLineSpacing::AtLeastTwips(tw));
    }
    if let Some(extra) = line_spacing
        && let Some(tw) = parse_odf_length_twips(extra)
        && tw > 0
    {
        return Some(OdtLineSpacing::AtLeastTwips(240i32.saturating_add(tw)));
    }
    None
}

fn parse_nonneg_emu(raw: &str) -> Option<u32> {
    parse_odf_length_emu(raw).and_then(|e| u32::try_from(e.max(0)).ok())
}

fn well_known_ooxml_style_id(family: OdtStyleFamily, name: &str) -> Option<&'static str> {
    match (family, name) {
        (OdtStyleFamily::Paragraph, "Standard") => Some("Normal"),
        (OdtStyleFamily::Paragraph, "Text_20_body" | "Text body") => Some("BodyText"),
        (OdtStyleFamily::Paragraph, "Heading_20_1" | "Heading 1") => Some("Heading1"),
        (OdtStyleFamily::Paragraph, "Heading_20_2" | "Heading 2") => Some("Heading2"),
        (OdtStyleFamily::Paragraph, "Heading_20_3" | "Heading 3") => Some("Heading3"),
        (OdtStyleFamily::Paragraph, "Heading_20_4" | "Heading 4") => Some("Heading4"),
        (OdtStyleFamily::Paragraph, "Heading_20_5" | "Heading 5") => Some("Heading5"),
        (OdtStyleFamily::Paragraph, "Heading_20_6" | "Heading 6") => Some("Heading6"),
        (OdtStyleFamily::Paragraph, "Heading_20_7" | "Heading 7") => Some("Heading7"),
        (OdtStyleFamily::Paragraph, "Heading_20_8" | "Heading 8") => Some("Heading8"),
        (OdtStyleFamily::Paragraph, "Heading_20_9" | "Heading 9") => Some("Heading9"),
        (OdtStyleFamily::Paragraph, "Title") => Some("Title"),
        (OdtStyleFamily::Paragraph, "Subtitle") => Some("Subtitle"),
        (OdtStyleFamily::Paragraph, "Quotations") => Some("Quote"),
        (OdtStyleFamily::Paragraph, "Preformatted_20_Text" | "Preformatted Text") => {
            Some("CodeBlock")
        }
        (OdtStyleFamily::Paragraph, "Footnote") => Some("FootnoteText"),
        (OdtStyleFamily::Paragraph, "Endnote") => Some("EndnoteText"),
        (OdtStyleFamily::Paragraph, "Header") => Some("Header"),
        (OdtStyleFamily::Paragraph, "Footer") => Some("Footer"),
        (OdtStyleFamily::Text, "Internet_20_link") => Some("Hyperlink"),
        (OdtStyleFamily::Text, "Footnote_20_Symbol" | "Footnote_20_anchor") => {
            Some("FootnoteReference")
        }
        (OdtStyleFamily::Text, "Endnote_20_Symbol" | "Endnote_20_anchor") => {
            Some("EndnoteReference")
        }
        _ => None,
    }
}

fn canonical_ooxml_display_name(style_id: &str, raw_display: &str) -> String {
    if let Some(level) = heading_level_from_style_id(style_id) {
        return format!("heading {level}");
    }
    match style_id {
        "Normal" => "Normal".to_owned(),
        "BodyText" => "Body Text".to_owned(),
        "Quote" => "Quote".to_owned(),
        "CodeBlock" => "CodeBlock".to_owned(),
        "FootnoteText" => "footnote text".to_owned(),
        "EndnoteText" => "endnote text".to_owned(),
        "FootnoteReference" => "footnote reference".to_owned(),
        "EndnoteReference" => "endnote reference".to_owned(),
        "Hyperlink" => "Hyperlink".to_owned(),
        _ => raw_display.replace("_20_", " "),
    }
}

fn heading_level_from_style_id(style_id: &str) -> Option<u8> {
    let suffix = style_id.strip_prefix("Heading")?;
    let lvl = suffix.parse::<u8>().ok()?;
    (1..=9).contains(&lvl).then_some(lvl)
}

/// Sanitizes an ODF style name into a valid XML `NCName` / OOXML `w:styleId`.
#[must_use]
pub fn sanitize_ooxml_style_id(raw: &str) -> String {
    let decoded = raw.replace("_20_", "_");
    let mut out = String::with_capacity(decoded.len().min(MAX_STYLE_ID_BYTES));
    for ch in decoded.chars() {
        if out.len() >= MAX_STYLE_ID_BYTES {
            break;
        }
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.') {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        return "Style".to_owned();
    }
    let needs_prefix = out
        .chars()
        .next()
        .is_none_or(|c| !(c.is_ascii_alphabetic() || c == '_'));
    let candidate = if needs_prefix {
        format!("S_{out}")
    } else {
        out
    };
    if is_xml_ncname(&candidate) {
        candidate
    } else {
        "Style".to_owned()
    }
}

fn deduplicate_style_id(base: &str, used: &mut BTreeSet<String>) -> String {
    if used.insert(base.to_owned()) {
        return base.to_owned();
    }
    for n in 2u32..100_000 {
        let candidate = format!("{base}_{n}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
    }
    format!("{base}_overflow")
}

#[cfg(test)]
mod tests {
    use rocx_contracts::{PartId, ResourceLimits};
    use rocx_store::{OoxmlPackage, read_xml_bounded, write_zip_deterministic};

    use super::{
        OdtLineSpacing, OdtStrike, OdtStyleCatalog, OdtStyleFamily, OdtStyleScope, OdtTextBg,
        OdtVertAlign, OoxmlNumInstance, sanitize_ooxml_style_id,
    };
    use crate::IoError;
    use crate::limits::MAX_ODT_STYLES;
    use crate::odt::package::{
        ODF_FO_NS, ODF_LOEXT_NS, ODF_OFFICE_NS, ODF_STYLE_NS, ODF_SVG_NS, ODF_TEXT_NS,
    };

    fn wrap_styles_doc(inner: &str) -> Vec<u8> {
        format!(
            r#"<office:document-styles xmlns:office="{ODF_OFFICE_NS}" xmlns:style="{ODF_STYLE_NS}" xmlns:text="{ODF_TEXT_NS}" xmlns:fo="{ODF_FO_NS}" xmlns:svg="{ODF_SVG_NS}" xmlns:loext="{ODF_LOEXT_NS}">{inner}</office:document-styles>"#
        )
        .into_bytes()
    }

    fn wrap_content_doc(inner: &str) -> Vec<u8> {
        format!(
            r#"<office:document-content xmlns:office="{ODF_OFFICE_NS}" xmlns:style="{ODF_STYLE_NS}" xmlns:text="{ODF_TEXT_NS}" xmlns:fo="{ODF_FO_NS}" xmlns:svg="{ODF_SVG_NS}">{inner}</office:document-content>"#
        )
        .into_bytes()
    }

    fn sample_catalog_for_resolution() -> OdtStyleCatalog {
        let styles_xml = wrap_styles_doc(
            r##"
            <office:font-face-decls>
                <style:font-face style:name="LibSerif" svg:font-family="'Liberation Serif', serif"/>
            </office:font-face-decls>
            <office:styles>
                <style:default-style style:family="paragraph">
                    <style:text-properties style:font-name="LibSerif" fo:font-size="12pt" fo:language="en" fo:country="US"/>
                </style:default-style>
                <style:style style:name="Standard" style:family="paragraph"/>
                <style:style style:name="Heading_20_1" style:display-name="Heading 1" style:family="paragraph" style:parent-style-name="Standard" style:next-style-name="Text_20_body" style:default-outline-level="1">
                    <style:paragraph-properties fo:margin-top="12pt" fo:margin-bottom="6pt" fo:keep-with-next="always"/>
                    <style:text-properties fo:font-size="150%" fo:font-weight="bold" fo:color="#1f4e79"/>
                </style:style>
                <style:style style:name="Text_20_body" style:family="paragraph" style:parent-style-name="Standard"/>
                <style:style style:name="123_20_Custom!" style:family="paragraph" style:parent-style-name="Standard"/>
                <style:style style:name="Emphasis" style:family="text">
                    <style:text-properties fo:font-style="italic"/>
                </style:style>
            </office:styles>
            <office:automatic-styles>
                <style:style style:name="P1" style:family="paragraph" style:parent-style-name="Standard">
                    <style:paragraph-properties fo:text-align="right"/>
                </style:style>
            </office:automatic-styles>
            "##,
        );
        let content_xml = wrap_content_doc(
            r##"
            <office:automatic-styles>
                <style:style style:name="P1" style:family="paragraph" style:parent-style-name="Heading_20_1">
                    <style:paragraph-properties fo:text-align="center" fo:line-height="150%" fo:margin-left="0.5in" fo:text-indent="-0.25in" fo:border="0.75pt solid #000000" fo:background-color="#f2f2f2"/>
                    <style:text-properties fo:font-size="120%" fo:font-style="italic" style:text-underline-style="solid" style:text-underline-width="bold" style:text-line-through-style="solid" style:text-position="super 58%" fo:background-color="#ffff00" fo:text-transform="uppercase" fo:letter-spacing="1pt" text:display="none"/>
                </style:style>
                <style:style style:name="T1" style:family="text" style:parent-style-name="Emphasis">
                    <style:text-properties fo:font-size="80%" fo:font-variant="small-caps" style:text-line-through-style="solid" style:text-line-through-type="double"/>
                </style:style>
            </office:automatic-styles>
            "##,
        );
        let sr = read_xml_bounded(&styles_xml, &ResourceLimits::DEFAULT).expect("styles");
        let cr = read_xml_bounded(&content_xml, &ResourceLimits::DEFAULT).expect("content");
        OdtStyleCatalog::parse(Some(&sr), &cr).expect("parse styles")
    }

    #[test]
    fn maps_well_known_styles_and_isolates_automatic_scopes() {
        let cat = sample_catalog_for_resolution();
        assert_eq!(
            cat.ooxml_style_id(OdtStyleFamily::Paragraph, "Standard"),
            Some("Normal")
        );
        assert_eq!(
            cat.ooxml_style_id(OdtStyleFamily::Paragraph, "Heading_20_1"),
            Some("Heading1")
        );
        assert_eq!(
            cat.ooxml_style_id(OdtStyleFamily::Paragraph, "Text_20_body"),
            Some("BodyText")
        );
        assert_eq!(
            cat.ooxml_style_id(OdtStyleFamily::Paragraph, "123_20_Custom!"),
            Some("S_123_Custom_")
        );

        let hdr_p1 = cat.resolve_paragraph(OdtStyleScope::MasterHeaderFooter, Some("P1"));
        assert_eq!(hdr_p1.p_style_id.as_deref(), Some("Normal"));
        assert_eq!(hdr_p1.direct_para_props.align, Some("right"));
    }

    #[test]
    fn resolves_percentage_font_sizes_and_flattens_text_and_para_props() {
        let cat = sample_catalog_for_resolution();
        let body_p1 = cat.resolve_paragraph(OdtStyleScope::Content, Some("P1"));
        assert_eq!(body_p1.p_style_id.as_deref(), Some("Heading1"));
        assert_eq!(body_p1.named_outline_lvl, Some(0));
        assert_eq!(body_p1.effective_font_size_hp, 43);
        assert_eq!(body_p1.direct_text_props.font_size_hp, Some(43));
        assert_eq!(body_p1.direct_text_props.italic, Some(true));
        assert_eq!(body_p1.direct_text_props.strike, Some(OdtStrike::Single));
        assert_eq!(
            body_p1.direct_text_props.vert_align,
            Some(OdtVertAlign::Superscript)
        );
        assert_eq!(
            body_p1.direct_text_props.highlight_or_bg,
            Some(OdtTextBg::Highlight("yellow"))
        );
        assert_eq!(body_p1.direct_text_props.all_caps, Some(true));
        assert_eq!(body_p1.direct_text_props.letter_spacing_twips, Some(20));
        assert_eq!(body_p1.direct_text_props.vanish, Some(true));
        assert_eq!(body_p1.direct_para_props.align, Some("center"));
        assert_eq!(
            body_p1.direct_para_props.line_spacing,
            Some(OdtLineSpacing::Auto(360))
        );
        assert_eq!(body_p1.direct_para_props.indent_left_twips, Some(720));
        assert_eq!(body_p1.direct_para_props.first_line_twips, Some(-360));
        assert!(body_p1.direct_para_props.borders.has_visible_border());

        let t1 = cat.resolve_text(
            OdtStyleScope::Content,
            Some("T1"),
            body_p1.effective_font_size_hp,
        );
        assert_eq!(t1.r_style_id.as_deref(), Some("Emphasis"));
        assert_eq!(t1.effective_font_size_hp, 34);
        assert_eq!(t1.direct_text_props.small_caps, Some(true));
        assert_eq!(t1.direct_text_props.strike, Some(OdtStrike::Double));
    }

    #[test]
    fn emitted_styles_xml_validates_in_ooxml_package() {
        let cat = sample_catalog_for_resolution();
        let styles_out = cat.build_styles_xml().expect("build styles.xml");
        assert!(styles_out.contains(r#"styleId="Normal""#));
        assert!(styles_out.contains(r#"styleId="DefaultParagraphFont""#));
        assert!(styles_out.contains(r#"styleId="TableNormal""#));
        assert!(styles_out.contains(r#"styleId="NoList""#));
        assert!(styles_out.contains(r#"styleId="Heading1""#));
        assert!(styles_out.contains(r#"styleId="Heading6""#));
        assert!(styles_out.contains(r#"w:ascii="Liberation Serif""#));
        assert!(styles_out.contains(r#"w:sz w:val="36""#));
        assert!(styles_out.contains(r#"w:next w:val="BodyText""#));

        let bytes = write_zip_deterministic(&[
            (
                "[Content_Types].xml".to_owned(),
                br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/><Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/></Types>"#.as_slice(),
            ),
            (
                "_rels/.rels".to_owned(),
                br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#.as_slice(),
            ),
            (
                "word/_rels/document.xml.rels".to_owned(),
                br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/></Relationships>"#.as_slice(),
            ),
            (
                "word/document.xml".to_owned(),
                br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Hi</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#.as_slice(),
            ),
            ("word/styles.xml".to_owned(), styles_out.as_bytes()),
            (
                "word/settings.xml".to_owned(),
                br#"<w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:defaultTabStop w:val="720"/></w:settings>"#.as_slice(),
            ),
        ])
        .expect("write zip");
        let (pkg, warnings) =
            OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("open");
        assert!(warnings.is_empty());
        assert!(
            pkg.part(&PartId::new("word/styles.xml").expect("part"))
                .is_some()
        );
    }

    #[test]
    fn resolves_table_graphic_notes_and_well_known_style_collisions() {
        let styles_xml = wrap_styles_doc(
            r##"
            <office:styles>
                <style:style style:name="Heading 1" style:family="paragraph"/>
                <style:style style:name="Heading_20_1" style:family="paragraph"/>
                <text:notes-configuration text:note-class="footnote" style:num-format="i" text:start-value="2" text:footnotes-position="page" text:start-numbering-at="page"/>
                <text:notes-configuration text:note-class="endnote" style:num-format="I" text:start-value="1"/>
            </office:styles>
            "##,
        );
        let content_xml = wrap_content_doc(
            r##"
            <office:automatic-styles>
                <style:style style:name="Tbl1" style:family="table">
                    <style:table-properties style:width="6in" fo:background-color="#fafafa"/>
                </style:style>
                <style:style style:name="Col1" style:family="table-column">
                    <style:table-column-properties style:column-width="2in" style:rel-column-width="2*"/>
                </style:style>
                <style:style style:name="Row1" style:family="table-row">
                    <style:table-row-properties style:row-height="0.5in" fo:keep-together="always"/>
                </style:style>
                <style:style style:name="Cell1" style:family="table-cell">
                    <style:table-cell-properties fo:padding="0.1in" fo:border="1pt solid #333333" style:vertical-align="middle" style:writing-mode="tb-rl"/>
                </style:style>
                <style:style style:name="Gr1" style:family="graphic">
                    <style:graphic-properties style:wrap="run-through" style:run-through="background" style:horizontal-pos="center" style:horizontal-rel="page" style:vertical-pos="top" style:vertical-rel="page" fo:clip="rect(10pt, 5pt, 10pt, 5pt)"/>
                </style:style>
            </office:automatic-styles>
            "##,
        );
        let sr = read_xml_bounded(&styles_xml, &ResourceLimits::DEFAULT).expect("styles");
        let cr = read_xml_bounded(&content_xml, &ResourceLimits::DEFAULT).expect("content");
        let cat = OdtStyleCatalog::parse(Some(&sr), &cr).expect("parse");

        let id1 = cat.ooxml_style_id(OdtStyleFamily::Paragraph, "Heading 1");
        let id2 = cat.ooxml_style_id(OdtStyleFamily::Paragraph, "Heading_20_1");
        assert_eq!(id1, Some("Heading1"));
        assert!(id2.is_some() && id2 != id1);

        let tbl = cat.resolve_table(OdtStyleScope::Content, Some("Tbl1"));
        assert_eq!(tbl.width_twips, Some(8_640));
        let col = cat.resolve_table_col(OdtStyleScope::Content, Some("Col1"));
        assert_eq!(col.width_twips, Some(2_880));
        let row = cat.resolve_table_row(OdtStyleScope::Content, Some("Row1"));
        assert_eq!(row.height_twips, Some(720));
        assert!(row.height_is_exact);
        assert_eq!(row.cant_split, Some(true));
        let cell = cat.resolve_table_cell(OdtStyleScope::Content, Some("Cell1"));
        assert_eq!(cell.v_align, Some("center"));
        assert_eq!(cell.text_direction, Some("tbRl"));
        assert!(cell.has_visible_borders_or_shading());
        let gr = cat.resolve_graphic(OdtStyleScope::Content, Some("Gr1"));
        assert!(gr.behind_doc);
        assert_eq!(gr.horiz_pos, Some("center"));
        assert_eq!(gr.horiz_rel, "page");
        assert!(cat.footnote_config().is_some());
        assert!(cat.endnote_config().is_some());
    }

    #[test]
    fn enforces_max_odt_styles_and_guards_inheritance_cycles() {
        let mut many = String::from("<office:styles>");
        for i in 0..=MAX_ODT_STYLES {
            many.push_str(&format!(
                r#"<style:style style:name="S{i}" style:family="paragraph"/>"#
            ));
        }
        many.push_str("</office:styles>");
        let sr = read_xml_bounded(&wrap_styles_doc(&many), &ResourceLimits::DEFAULT).unwrap();
        let cr = read_xml_bounded(&wrap_content_doc(""), &ResourceLimits::DEFAULT).unwrap();
        assert!(matches!(
            OdtStyleCatalog::parse(Some(&sr), &cr),
            Err(IoError::LimitExceeded(_))
        ));

        let cycle_styles = wrap_styles_doc(
            r#"
            <office:styles>
                <style:style style:name="A" style:family="paragraph" style:parent-style-name="B"/>
                <style:style style:name="B" style:family="paragraph" style:parent-style-name="A"/>
            </office:styles>
            "#,
        );
        let csr = read_xml_bounded(&cycle_styles, &ResourceLimits::DEFAULT).unwrap();
        let cat = OdtStyleCatalog::parse(Some(&csr), &cr).expect("cyclic styles must not hang");
        let resolved = cat.resolve_paragraph(OdtStyleScope::Content, Some("A"));
        assert_eq!(resolved.p_style_id.as_deref(), Some("A"));
        let xml = cat.build_styles_xml().expect("styles xml");
        assert!(xml.contains(r#"styleId="A""#));
        assert!(xml.contains(r#"styleId="B""#));
    }

    #[test]
    fn parses_list_styles_page_layouts_master_pages_and_sanitizes_ids() {
        assert_eq!(sanitize_ooxml_style_id("My_20_Style"), "My_Style");
        assert_eq!(sanitize_ooxml_style_id("123"), "S_123");
        assert_eq!(sanitize_ooxml_style_id(""), "Style");

        let styles_xml = wrap_styles_doc(
            r#"
            <office:styles>
                <text:list-style style:name="L1">
                    <text:list-level-style-number text:level="1" style:num-format="I" style:num-prefix="(" style:num-suffix=")" text:start-value="3">
                        <style:list-level-properties text:space-before="0.25in" text:min-label-width="0.25in"/>
                    </text:list-level-style-number>
                    <text:list-level-style-bullet text:level="2" text:bullet-char="▪">
                        <style:list-level-properties style:list-level-position-and-space-mode="label-alignment">
                            <style:list-level-label-alignment text:label-followed-by="space" fo:margin-left="1in" fo:text-indent="-0.25in"/>
                        </style:list-level-properties>
                    </text:list-level-style-bullet>
                </text:list-style>
            </office:styles>
            <office:automatic-styles>
                <style:page-layout style:name="pm1">
                    <style:page-layout-properties fo:page-width="11in" fo:page-height="8.5in" style:print-orientation="landscape" fo:margin="0.75in">
                        <style:columns fo:column-count="2" fo:column-gap="0.5in">
                            <style:column-sep/>
                        </style:columns>
                    </style:page-layout-properties>
                </style:page-layout>
            </office:automatic-styles>
            <office:master-styles>
                <style:master-page style:name="Landscape" style:page-layout-name="pm1">
                    <style:header><text:p>Hdr</text:p></style:header>
                    <loext:header-first><text:p>First</text:p></loext:header-first>
                    <style:header-left><text:p>Even</text:p></style:header-left>
                    <style:footer><text:p>Ftr</text:p></style:footer>
                </style:master-page>
            </office:master-styles>
            "#,
        );
        let sr = read_xml_bounded(&styles_xml, &ResourceLimits::DEFAULT).unwrap();
        let cr = read_xml_bounded(&wrap_content_doc(""), &ResourceLimits::DEFAULT).unwrap();
        let cat = OdtStyleCatalog::parse(Some(&sr), &cr).unwrap();

        let pl = cat.page_layout("pm1").expect("page layout");
        assert!(pl.landscape);
        assert_eq!(pl.width_twips, 15_840);
        assert_eq!(pl.height_twips, 12_240);
        assert_eq!(pl.margin_left_twips, 1080);
        assert_eq!(pl.col_count, 2);
        assert_eq!(pl.col_space_twips, 720);
        assert!(pl.col_sep);

        let mp = cat.master_page("Landscape").expect("master page");
        assert!(mp.header.is_some());
        assert!(mp.header_first.is_some());
        assert!(mp.header_left.is_some());
        assert!(mp.footer.is_some());

        let ls = cat
            .resolve_list_style(OdtStyleScope::Content, "L1")
            .unwrap();
        let num_xml = cat
            .build_numbering_xml(&[OoxmlNumInstance {
                num_id: 3,
                abstract_num_id: ls.abstract_num_id,
                start_overrides: vec![(0, 7)],
            }])
            .unwrap();
        assert!(num_xml.contains(r#"<w:numFmt w:val="upperRoman"/>"#));
        assert!(num_xml.contains(r#"<w:lvlText w:val="(%1)"/>"#));
        assert!(num_xml.contains(r#"<w:suff w:val="space"/>"#));
        assert!(num_xml.contains(r#"<w:startOverride w:val="7"/>"#));
    }

    #[test]
    fn resolves_named_text_props_by_ooxml_id_and_builtin_hyperlink_fallback() {
        let styles_xml = wrap_styles_doc(
            r##"
            <office:styles>
                <style:style style:name="Strong_20_Emphasis" style:family="text">
                    <style:text-properties fo:font-weight="bold"/>
                </style:style>
                <style:style style:name="BaseLink" style:family="text">
                    <style:text-properties fo:color="#123456"/>
                </style:style>
                <style:style style:name="Internet_20_link" style:family="text" style:parent-style-name="BaseLink">
                    <style:text-properties style:text-underline-style="solid" style:text-underline-type="single"/>
                </style:style>
            </office:styles>
            "##,
        );
        let sr = read_xml_bounded(&styles_xml, &ResourceLimits::DEFAULT).expect("styles");
        let cr =
            read_xml_bounded(&wrap_content_doc(""), &ResourceLimits::DEFAULT).expect("content");
        let cat = OdtStyleCatalog::parse(Some(&sr), &cr).expect("parse");

        let strong = cat.resolve_named_text_props(OdtStyleScope::Content, "Strong_Emphasis", 24);
        assert_eq!(strong.bold, Some(true));

        let custom_link = cat.resolve_named_text_props(OdtStyleScope::Content, "Hyperlink", 24);
        assert_eq!(custom_link.color.as_deref(), Some("123456"));
        assert_eq!(
            custom_link.underline.as_ref().map(|u| u.spec.style),
            Some("solid")
        );

        let fallback_cat = OdtStyleCatalog::parse(None, &cr).expect("empty catalog");
        let builtin_link =
            fallback_cat.resolve_named_text_props(OdtStyleScope::Content, "Hyperlink", 24);
        assert_eq!(builtin_link.color.as_deref(), Some("0563C1"));
        assert_eq!(
            builtin_link.underline.as_ref().map(|u| u.spec.style),
            Some("solid")
        );
    }

    #[test]
    fn resolves_drop_cap_word_ladder_no_limit_and_positive_hyphenate_inheritance() {
        use super::{OdtBorders, write_pg_borders_xml};

        let styles_xml = wrap_styles_doc(
            r#"
            <office:styles>
                <style:default-style style:family="paragraph">
                    <style:paragraph-properties fo:hyphenation-ladder-count="no-limit"/>
                    <style:text-properties fo:hyphenate="false" fo:hyphenation-remain-char-count="4" fo:hyphenation-push-char-count="4"/>
                </style:default-style>
                <style:style style:name="Standard" style:family="paragraph"/>
                <style:style style:name="NoHyphen" style:family="paragraph" style:parent-style-name="Standard">
                    <style:text-properties fo:hyphenate="false"/>
                </style:style>
                <style:style style:name="HyphenOn" style:family="paragraph" style:parent-style-name="NoHyphen">
                    <style:text-properties fo:hyphenate="true"/>
                </style:style>
                <text:linenumbering-configuration text:number-lines="false"/>
            </office:styles>
            "#,
        );
        let sr = read_xml_bounded(&styles_xml, &ResourceLimits::DEFAULT).expect("styles");
        let cr =
            read_xml_bounded(&wrap_content_doc(""), &ResourceLimits::DEFAULT).expect("content");
        let cat = OdtStyleCatalog::parse(Some(&sr), &cr).expect("parse");

        assert!(cat.line_numbering().is_none());
        let hs = cat.hyphenation_settings();
        assert!(!hs.auto_hyphenation);
        assert_eq!(hs.consecutive_hyphen_limit, 0);
        assert_eq!(hs.min_leading_chars, 4);
        assert_eq!(hs.min_trailing_chars, 4);
        assert_eq!(hs.min_word_length, 8);

        let named_xml = cat.build_styles_xml().expect("styles xml");
        assert!(named_xml.contains("<w:suppressAutoHyphens/>"));
        assert!(named_xml.contains(r#"<w:suppressAutoHyphens w:val="0"/>"#));

        let mut empty_pg_borders = String::new();
        write_pg_borders_xml(&mut empty_pg_borders, &OdtBorders::default()).expect("empty borders");
        assert!(empty_pg_borders.is_empty());
    }

    #[test]
    fn office_document_single_xml_root_word_normal_ids_and_cell_text_direction() {
        let single_doc = format!(
            r#"<office:document xmlns:office="{ODF_OFFICE_NS}" xmlns:style="{ODF_STYLE_NS}" xmlns:text="{ODF_TEXT_NS}" xmlns:fo="{ODF_FO_NS}" xmlns:loext="{ODF_LOEXT_NS}">
                <office:styles>
                    <style:style style:name="Normal" style:family="paragraph"/>
                    <style:style style:name="DefaultParagraphFont" style:family="text"/>
                    <style:style style:name="BlockText" style:family="paragraph"/>
                </office:styles>
                <office:automatic-styles>
                    <style:page-layout style:name="Mpm1"/>
                    <style:style style:name="CellTbRl" style:family="table-cell">
                        <style:table-cell-properties style:writing-mode="tb-rl"/>
                    </style:style>
                    <style:style style:name="CellBtLr" style:family="table-cell">
                        <style:table-cell-properties loext:writing-mode="bt-lr"/>
                    </style:style>
                </office:automatic-styles>
                <office:master-styles>
                    <style:master-page style:name="Standard" style:page-layout-name="Mpm1"/>
                </office:master-styles>
                <office:body><office:text><text:p text:style-name="Normal">Hi</text:p></office:text></office:body>
            </office:document>"#
        )
        .into_bytes();
        let cr = read_xml_bounded(&single_doc, &ResourceLimits::DEFAULT).expect("single xml");
        let cat = OdtStyleCatalog::parse(None, &cr).expect("parse office:document");
        assert!(cat.master_page("Standard").is_some());
        assert_eq!(
            cat.resolve_paragraph(OdtStyleScope::Content, Some("Normal"))
                .p_style_id
                .as_deref(),
            Some("Normal")
        );
        assert_eq!(
            cat.resolve_text(OdtStyleScope::Content, Some("DefaultParagraphFont"), 24)
                .r_style_id
                .as_deref(),
            Some("DefaultParagraphFont")
        );
        assert_eq!(
            cat.resolve_table_cell(OdtStyleScope::Content, Some("CellTbRl"))
                .text_direction,
            Some("tbRl")
        );
        assert_eq!(
            cat.resolve_table_cell(OdtStyleScope::Content, Some("CellBtLr"))
                .text_direction,
            Some("btLr")
        );
        let styles_xml = cat.build_styles_xml().expect("build styles");
        assert!(styles_xml.contains(r#"w:styleId="Normal""#));
        assert!(styles_xml.contains(r#"w:styleId="DefaultParagraphFont""#));
    }

    #[test]
    fn default_paragraph_without_spacing_does_not_inject_word_spacing() {
        let styles_doc = br#"<?xml version="1.0" encoding="UTF-8"?>
            <office:document-styles
                xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
                xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0"
                xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0">
                <office:styles>
                    <style:default-style style:family="paragraph">
                        <style:paragraph-properties style:line-break="strict"/>
                    </style:default-style>
                </office:styles>
            </office:document-styles>"#;
        let sr = read_xml_bounded(styles_doc, &ResourceLimits::DEFAULT).expect("styles xml");
        let empty_content = br#"<?xml version="1.0" encoding="UTF-8"?>
            <office:document-content
                xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0">
                <office:body><office:text/></office:body>
            </office:document-content>"#;
        let cr = read_xml_bounded(empty_content, &ResourceLimits::DEFAULT).expect("content xml");
        let cat = OdtStyleCatalog::parse(Some(&sr), &cr).expect("parse styles");
        let styles_xml = cat.build_styles_xml().expect("build styles");
        assert!(
            styles_xml.contains("<w:pPrDefault><w:pPr/></w:pPrDefault>"),
            "unexpected synthetic docDefaults spacing: {styles_xml}"
        );
    }
}
