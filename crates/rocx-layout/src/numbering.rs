//! OOXML `word/numbering.xml` parser, multilevel counter state machine,
//! numeral/bullet formatters, `lvlOverride`/`lvlRestart` handling, and
//! `IgnoreIndentAsNumberingTabStop` behavior.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rocx_contracts::{PartId, Twips};
use rocx_fonts::{detect_symbol_encoding, remap_symbol_char};
use rocx_store::field_switches::{
    capitalize_first, cardinal_words, format_ordinal, format_ordinal_text, format_upper_letter,
    format_upper_roman,
};
use rocx_store::{OoxmlElement, OoxmlPackage, OoxmlProperty, REL_TYPE_NUMBERING, TargetMode};
use serde::{Deserialize, Serialize};

use crate::cascade::{
    ResolvedRunStyle, ResolvedTabStop, StyleCascade, TabStopAlignment, TabStopLeader, clamp_pt,
    clamp_signed_pt, extract_simple_wml_props, find_wml_child, on_off_str, parse_tabs_element,
    parse_twips_measure,
};
use crate::compat::{CompatibilityProfile, CompatibilityRule};
use crate::drawing::{
    attr_opt_i64, attr_str, emu_i64_to_pt, find_descendant_named, find_svg_blip_rel_id,
};
use crate::header_footer::{any_rel_attr, parse_css_length_pt, parse_css_props};
use crate::limits::{
    MAX_DRAWING_EXTENT_PT, MAX_LEVEL_INDENT_PT, MAX_LIST_VALUE, MAX_LVL_OVERRIDES,
    MAX_LVL_TEXT_LENGTH, MAX_MARKER_TEXT_LENGTH, MAX_NUM_STYLE_LINK_HOPS,
    MAX_NUMBERING_DEFINITIONS, MAX_STYLE_ID_LEN,
};

/// Numbering display format (`ST_NumberFormat`, ECMA-376 §17.18.59).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum NumberFormat {
    #[default]
    Decimal = 0,
    DecimalZero = 1,
    UpperRoman = 2,
    LowerRoman = 3,
    UpperLetter = 4,
    LowerLetter = 5,
    Ordinal = 6,
    CardinalText = 7,
    OrdinalText = 8,
    Hex = 9,
    Chicago = 10,
    NumberInDash = 11,
    Bullet = 12,
    None = 13,
    Ganada = 14,
    Chosung = 15,
    KoreanDigital = 16,
    KoreanDigital2 = 17,
    KoreanCounting = 18,
    KoreanLegal = 19,
    Aiueo = 20,
    AiueoFullWidth = 21,
    Iroha = 22,
    IrohaFullWidth = 23,
    JapaneseCounting = 24,
    JapaneseDigitalTenThousand = 25,
    JapaneseLegal = 26,
    IdeographDigital = 27,
    ChineseCounting = 28,
    ChineseCountingThousand = 29,
    ChineseLegalSimplified = 30,
    IdeographTraditional = 31,
    IdeographZodiac = 32,
    IdeographZodiacTraditional = 33,
    IdeographLegalTraditional = 34,
    TaiwaneseCounting = 35,
    TaiwaneseCountingThousand = 36,
    TaiwaneseDigital = 37,
    Hebrew1 = 38,
    Hebrew2 = 39,
    ArabicAlpha = 40,
    ArabicAbjad = 41,
    HindiVowels = 42,
    HindiConsonants = 43,
    HindiNumbers = 44,
    HindiCounting = 45,
    ThaiLetters = 46,
    ThaiNumbers = 47,
    ThaiCounting = 48,
    VietnameseCounting = 49,
    RussianLower = 50,
    RussianUpper = 51,
    BahtText = 52,
    DollarText = 53,
    Bulgarian = 54,
    DecimalFullWidth = 55,
    DecimalFullWidth2 = 56,
    DecimalHalfWidth = 57,
    DecimalEnclosedCircle = 58,
    DecimalEnclosedCircleChinese = 59,
    DecimalEnclosedFullstop = 60,
    DecimalEnclosedParen = 61,
    IdeographEnclosedCircle = 62,
    Custom = 63,
}

const WML_NUMBER_FORMATS: &[(&str, NumberFormat)] = &[
    ("decimal", NumberFormat::Decimal),
    ("decimalZero", NumberFormat::DecimalZero),
    ("upperRoman", NumberFormat::UpperRoman),
    ("lowerRoman", NumberFormat::LowerRoman),
    ("upperLetter", NumberFormat::UpperLetter),
    ("lowerLetter", NumberFormat::LowerLetter),
    ("ordinal", NumberFormat::Ordinal),
    ("cardinalText", NumberFormat::CardinalText),
    ("ordinalText", NumberFormat::OrdinalText),
    ("hex", NumberFormat::Hex),
    ("chicago", NumberFormat::Chicago),
    ("numberInDash", NumberFormat::NumberInDash),
    ("bullet", NumberFormat::Bullet),
    ("none", NumberFormat::None),
    ("ganada", NumberFormat::Ganada),
    ("chosung", NumberFormat::Chosung),
    ("koreanDigital", NumberFormat::KoreanDigital),
    ("koreanDigital2", NumberFormat::KoreanDigital2),
    ("koreanCounting", NumberFormat::KoreanCounting),
    ("koreanLegal", NumberFormat::KoreanLegal),
    ("aiueo", NumberFormat::Aiueo),
    ("aiueoFullWidth", NumberFormat::AiueoFullWidth),
    ("iroha", NumberFormat::Iroha),
    ("irohaFullWidth", NumberFormat::IrohaFullWidth),
    ("japaneseCounting", NumberFormat::JapaneseCounting),
    (
        "japaneseDigitalTenThousand",
        NumberFormat::JapaneseDigitalTenThousand,
    ),
    ("japaneseLegal", NumberFormat::JapaneseLegal),
    ("ideographDigital", NumberFormat::IdeographDigital),
    ("chineseCounting", NumberFormat::ChineseCounting),
    (
        "chineseCountingThousand",
        NumberFormat::ChineseCountingThousand,
    ),
    (
        "chineseLegalSimplified",
        NumberFormat::ChineseLegalSimplified,
    ),
    ("ideographTraditional", NumberFormat::IdeographTraditional),
    ("ideographZodiac", NumberFormat::IdeographZodiac),
    (
        "ideographZodiacTraditional",
        NumberFormat::IdeographZodiacTraditional,
    ),
    (
        "ideographLegalTraditional",
        NumberFormat::IdeographLegalTraditional,
    ),
    ("taiwaneseCounting", NumberFormat::TaiwaneseCounting),
    (
        "taiwaneseCountingThousand",
        NumberFormat::TaiwaneseCountingThousand,
    ),
    ("taiwaneseDigital", NumberFormat::TaiwaneseDigital),
    ("hebrew1", NumberFormat::Hebrew1),
    ("hebrew2", NumberFormat::Hebrew2),
    ("arabicAlpha", NumberFormat::ArabicAlpha),
    ("arabicAbjad", NumberFormat::ArabicAbjad),
    ("hindiVowels", NumberFormat::HindiVowels),
    ("hindiConsonants", NumberFormat::HindiConsonants),
    ("hindiNumbers", NumberFormat::HindiNumbers),
    ("hindiCounting", NumberFormat::HindiCounting),
    ("thaiLetters", NumberFormat::ThaiLetters),
    ("thaiNumbers", NumberFormat::ThaiNumbers),
    ("thaiCounting", NumberFormat::ThaiCounting),
    ("vietnameseCounting", NumberFormat::VietnameseCounting),
    ("russianLower", NumberFormat::RussianLower),
    ("lowerRussian", NumberFormat::RussianLower),
    ("russianUpper", NumberFormat::RussianUpper),
    ("upperRussian", NumberFormat::RussianUpper),
    ("bahtText", NumberFormat::BahtText),
    ("dollarText", NumberFormat::DollarText),
    ("bulgarian", NumberFormat::Bulgarian),
    ("lowerBulgarian", NumberFormat::Bulgarian),
    ("bulgarianLower", NumberFormat::Bulgarian),
    ("decimalFullWidth", NumberFormat::DecimalFullWidth),
    ("decimalFullWidth2", NumberFormat::DecimalFullWidth2),
    ("decimalHalfWidth", NumberFormat::DecimalHalfWidth),
    ("decimalEnclosedCircle", NumberFormat::DecimalEnclosedCircle),
    (
        "decimalEnclosedCircleChinese",
        NumberFormat::DecimalEnclosedCircleChinese,
    ),
    (
        "decimalEnclosedFullstop",
        NumberFormat::DecimalEnclosedFullstop,
    ),
    ("decimalEnclosedParen", NumberFormat::DecimalEnclosedParen),
    (
        "ideographEnclosedCircle",
        NumberFormat::IdeographEnclosedCircle,
    ),
    ("custom", NumberFormat::Custom),
];

impl NumberFormat {
    /// Parses a `w:numFmt/@w:val` string into a [`NumberFormat`].
    #[must_use]
    pub fn from_wml(raw: &str) -> Self {
        WML_NUMBER_FORMATS
            .iter()
            .find(|&&(key, _)| key == raw)
            .map_or(Self::Decimal, |&(_, fmt)| fmt)
    }

    /// Returns the canonical OOXML `ST_NumberFormat` token string.
    #[must_use]
    pub fn to_wml(self) -> &'static str {
        WML_NUMBER_FORMATS
            .iter()
            .find(|&&(_, fmt)| fmt == self)
            .map_or("decimal", |&(key, _)| key)
    }

    /// Formats a list counter according to this numbering format.
    #[must_use]
    pub fn format_value(self, value: u32) -> String {
        self.format_value_with_custom(value, None)
    }

    /// Formats a list counter with an optional `w:numFmt/@w:format` custom pattern.
    #[must_use]
    pub fn format_value_with_custom(self, value: u32, custom_format: Option<&str>) -> String {
        let n = value.min(MAX_LIST_VALUE);
        if let Some(s) = try_format_basic(self, n) {
            return s;
        }
        if let Some(s) = try_format_east_asian(self, n) {
            return s;
        }
        if let Some(s) = try_format_regional_and_text(self, n) {
            return s;
        }
        if let Some(s) = try_format_enclosed_or_custom(self, n, custom_format) {
            return s;
        }
        n.to_string()
    }
}

/// Multilevel behavior classification (`ST_MultiLevelType`, ECMA-376 §17.18.57).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum MultiLevelType {
    SingleLevel = 0,
    #[default]
    Multilevel = 1,
    HybridMultilevel = 2,
}

impl MultiLevelType {
    fn from_wml(raw: &str) -> Self {
        match raw {
            "singleLevel" => Self::SingleLevel,
            "hybridMultilevel" => Self::HybridMultilevel,
            _ => Self::Multilevel,
        }
    }
}

/// Legacy Word 6.0/95 numbering fallback geometry (`w:lvl/w:legacy`, ECMA-376 §17.9.7).
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct LegacyNumberingSpec {
    pub legacy: bool,
    pub legacy_space_pt: f64,
    pub legacy_indent_pt: f64,
}

/// Resolved picture bullet metadata (`w:numPicBullet` / `w:lvlPicBulletId`).
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedPicBullet {
    pub numbering_part_id: PartId,
    pub rel_id: Arc<str>,
    pub width_pt: Option<f64>,
    pub height_pt: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
struct NumPicBulletDef {
    id: String,
    rel_id: String,
    width_pt: Option<f64>,
    height_pt: Option<f64>,
}

/// Alignment of a list marker inside its hanging slot (`w:lvlJc`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum ListMarkerAlign {
    #[default]
    Left = 0,
    Center = 1,
    Right = 2,
}

impl ListMarkerAlign {
    fn from_wml(raw: &str) -> Self {
        match raw {
            "center" => Self::Center,
            "right" | "end" => Self::Right,
            _ => Self::Left,
        }
    }
}

/// Separator following a list marker (`w:suff`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum NumberingSuffix {
    #[default]
    Tab = 0,
    Space = 1,
    Nothing = 2,
}

impl NumberingSuffix {
    fn from_wml(raw: &str) -> Self {
        match raw {
            "space" => Self::Space,
            "nothing" => Self::Nothing,
            _ => Self::Tab,
        }
    }

    /// Returns the literal separator suffix string (`"\t"`, `" "`, or `""`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Tab => "\t",
            Self::Space => " ",
            Self::Nothing => "",
        }
    }
}

/// Indentation and presence flags parsed from `w:lvl/w:pPr/w:ind`.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct NumberingLevelIndent {
    pub left_pt: f64,
    pub right_pt: f64,
    pub hanging_pt: f64,
    pub first_line_pt: f64,
    pub stated_left: bool,
    pub stated_right: bool,
    pub stated_first_line_offset: bool,
}

/// Definition of a single numbering level (`w:lvl`).
#[derive(Debug, Clone, PartialEq)]
pub struct NumberingLevel {
    pub ilvl: u8,
    pub start: u32,
    pub num_fmt: NumberFormat,
    pub num_fmt_custom: Option<String>,
    pub lvl_text: String,
    pub lvl_jc: ListMarkerAlign,
    pub suff: NumberingSuffix,
    pub lvl_restart: Option<u32>,
    pub is_lgl: bool,
    pub p_style: Option<String>,
    pub pic_bullet_id: Option<String>,
    pub legacy: Option<LegacyNumberingSpec>,
    pub indent: NumberingLevelIndent,
    pub tabs: Vec<ResolvedTabStop>,
    pub r_pr: Vec<OoxmlProperty>,
    pub vanish: bool,
}

impl Default for NumberingLevel {
    fn default() -> Self {
        Self {
            ilvl: 0,
            start: 1,
            num_fmt: NumberFormat::Decimal,
            num_fmt_custom: None,
            lvl_text: String::new(),
            lvl_jc: ListMarkerAlign::Left,
            suff: NumberingSuffix::Tab,
            lvl_restart: None,
            is_lgl: false,
            p_style: None,
            pic_bullet_id: None,
            legacy: None,
            indent: NumberingLevelIndent::default(),
            tabs: Vec::new(),
            r_pr: Vec::new(),
            vanish: false,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct LevelOverride {
    start_override: Option<u32>,
    level: Option<NumberingLevel>,
    level_has_explicit_start: bool,
}

#[derive(Debug, Clone, Default)]
struct AbstractNumDef {
    abstract_num_id: String,
    multi_level_type: MultiLevelType,
    levels: BTreeMap<u8, NumberingLevel>,
    num_style_link: Option<String>,
    style_link: Option<String>,
}

#[derive(Debug, Clone, Default)]
struct NumDef {
    num_id: String,
    abstract_num_id: String,
    overrides: BTreeMap<u8, LevelOverride>,
}

/// Resolved numbering marker and geometry emitted for a single list paragraph.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedListItem {
    pub num_id: String,
    pub abstract_num_id: String,
    pub ilvl: u8,
    pub num_fmt: NumberFormat,
    pub multi_level_type: MultiLevelType,
    pub marker_text: String,
    pub pic_bullet: Option<ResolvedPicBullet>,
    pub ordinal: Option<u32>,
    pub marker_align: ListMarkerAlign,
    pub suffix: NumberingSuffix,
    pub indent: NumberingLevelIndent,
    pub uses_indent_tab_stop: bool,
    pub numbering_tab_stop_pt: Option<f64>,
    pub explicit_numbering_tab_stop_pt: Option<f64>,
    pub marker_run_style: ResolvedRunStyle,
    pub counters: [u32; 9],
    pub p_style: Option<String>,
}

impl ResolvedListItem {
    /// Returns the marker text concatenated with its suffix (`"\t"`, `" "`, or `""`).
    #[must_use]
    pub fn marker_with_suffix(&self) -> String {
        format!("{}{}", self.marker_text, self.suffix.as_str())
    }
}

/// Snapshot of running numbering counters for multi-pass / checkpointed walks.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NumberingCounterSnapshot {
    counters: BTreeMap<String, [u32; 9]>,
    initialized: BTreeMap<String, [bool; 9]>,
    restarted_overrides: BTreeSet<(String, u8)>,
}

impl NumberingCounterSnapshot {
    /// Deterministic cross-OS hash of all list counters and override flags.
    #[must_use]
    pub(crate) fn stable_hash(&self) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325_u64;
        let mix = |hash: &mut u64, bytes: &[u8]| {
            for &b in bytes {
                *hash ^= u64::from(b);
                *hash = hash.wrapping_mul(0x0100_0000_01b3);
            }
        };
        mix(&mut h, &(self.counters.len() as u64).to_le_bytes());
        for (k, arr) in &self.counters {
            mix(&mut h, &(k.len() as u64).to_le_bytes());
            mix(&mut h, k.as_bytes());
            for &v in arr {
                mix(&mut h, &v.to_le_bytes());
            }
        }
        mix(&mut h, &(self.initialized.len() as u64).to_le_bytes());
        for (k, arr) in &self.initialized {
            mix(&mut h, &(k.len() as u64).to_le_bytes());
            mix(&mut h, k.as_bytes());
            for &b in arr {
                mix(&mut h, &[u8::from(b)]);
            }
        }
        mix(
            &mut h,
            &(self.restarted_overrides.len() as u64).to_le_bytes(),
        );
        for (k, lvl) in &self.restarted_overrides {
            mix(&mut h, &(k.len() as u64).to_le_bytes());
            mix(&mut h, k.as_bytes());
            mix(&mut h, &[*lvl]);
        }
        h
    }
}

/// Stateful OOXML numbering resolver keyed by `(abstractNumId, ilvl)`.
#[derive(Debug, Clone)]
pub struct NumberingResolver {
    abstract_nums: BTreeMap<String, AbstractNumDef>,
    nums: BTreeMap<String, NumDef>,
    pic_bullets: BTreeMap<String, NumPicBulletDef>,
    style_links: BTreeMap<String, String>,
    numbering_part_id: Option<PartId>,
    valid_pic_rel_ids: Option<BTreeSet<String>>,
    compat: CompatibilityProfile,
    cascade: StyleCascade,
    counters: BTreeMap<String, [u32; 9]>,
    initialized: BTreeMap<String, [bool; 9]>,
    restarted_overrides: BTreeSet<(String, u8)>,
}

mod advance_inherited;

mod lvl_element;
use self::lvl_element::{
    compute_explicit_numbering_tab_stop, compute_numbering_tab_stop, find_numbering_part,
    format_marker_text, lvl_restart_trigger_ilvl, parse_numbering_root,
};

mod format;
#[cfg(test)]
use self::format::format_korean_counting;
use self::format::{
    try_format_basic, try_format_east_asian, try_format_enclosed_or_custom,
    try_format_regional_and_text,
};

#[derive(Debug, Default)]
struct ParsedNumberingRoot {
    abstract_nums: BTreeMap<String, AbstractNumDef>,
    nums: BTreeMap<String, NumDef>,
    pic_bullets: BTreeMap<String, NumPicBulletDef>,
}

const HANGUL_DIGITS: [&str; 10] = ["영", "일", "이", "삼", "사", "오", "육", "칠", "팔", "구"];
const HANJA_DIGITS: [&str; 10] = ["零", "一", "二", "三", "四", "五", "六", "七", "八", "九"];
const SINO_DIGITS: [&str; 10] = ["", "일", "이", "삼", "사", "오", "육", "칠", "팔", "구"];

const IDEOGRAPH_DIGITS: [&str; 10] = ["〇", "一", "二", "三", "四", "五", "六", "七", "八", "九"];
const IDEOGRAPH_TRADITIONAL: [&str; 10] =
    ["甲", "乙", "丙", "丁", "戊", "己", "庚", "辛", "壬", "癸"];
const IDEOGRAPH_ZODIAC: [&str; 12] = [
    "子", "丑", "寅", "卯", "辰", "巳", "午", "未", "申", "酉", "戌", "亥",
];
const ENCLOSED_IDEOGRAPHS: [&str; 10] =
    ["㊀", "㊁", "㊂", "㊃", "㊄", "㊅", "㊆", "㊇", "㊈", "㊉"];

const AIUEO_HALF: [&str; 46] = [
    "ｱ", "ｲ", "ｳ", "ｴ", "ｵ", "ｶ", "ｷ", "ｸ", "ｹ", "ｺ", "ｻ", "ｼ", "ｽ", "ｾ", "ｿ", "ﾀ", "ﾁ", "ﾂ", "ﾃ",
    "ﾄ", "ﾅ", "ﾆ", "ﾇ", "ﾈ", "ﾉ", "ﾊ", "ﾋ", "ﾌ", "ﾍ", "ﾎ", "ﾏ", "ﾐ", "ﾑ", "ﾒ", "ﾓ", "ﾔ", "ﾕ", "ﾖ",
    "ﾗ", "ﾘ", "ﾙ", "ﾚ", "ﾛ", "ﾜ", "ｦ", "ﾝ",
];
const AIUEO_FULL: [&str; 46] = [
    "ア", "イ", "ウ", "エ", "オ", "カ", "キ", "ク", "ケ", "コ", "サ", "シ", "ス", "セ", "ソ", "タ",
    "チ", "ツ", "テ", "ト", "ナ", "ニ", "ヌ", "ネ", "ノ", "ハ", "ヒ", "フ", "ヘ", "ホ", "マ", "ミ",
    "ム", "メ", "モ", "ヤ", "ユ", "ヨ", "ラ", "リ", "ル", "レ", "ロ", "ワ", "ヲ", "ン",
];
const IROHA_HALF: [&str; 47] = [
    "ｲ", "ﾛ", "ﾊ", "ﾆ", "ﾎ", "ﾍ", "ﾄ", "ﾁ", "ﾘ", "ﾇ", "ﾙ", "ｦ", "ﾜ", "ｶ", "ﾖ", "ﾀ", "ﾚ", "ｿ", "ﾂ",
    "ﾈ", "ﾅ", "ﾗ", "ﾑ", "ｳ", "ｲ", "ﾉ", "ｵ", "ｸ", "ﾔ", "ﾏ", "ｹ", "ﾌ", "ｺ", "ｴ", "ﾃ", "ｱ", "ｻ", "ｷ",
    "ﾕ", "ﾒ", "ﾐ", "ｼ", "ｴ", "ﾋ", "ﾓ", "ｾ", "ｽ",
];
const IROHA_FULL: [&str; 47] = [
    "イ", "ロ", "ハ", "ニ", "ホ", "ヘ", "ト", "チ", "リ", "ヌ", "ル", "ヲ", "ワ", "カ", "ヨ", "タ",
    "レ", "ソ", "ツ", "ネ", "ナ", "ラ", "ム", "ウ", "ヰ", "ノ", "オ", "ク", "ヤ", "マ", "ケ", "フ",
    "コ", "エ", "テ", "ア", "サ", "キ", "ユ", "メ", "ミ", "シ", "ヱ", "ヒ", "モ", "セ", "ス",
];

struct CjkProfile {
    digits: [&'static str; 10],
    ten: &'static str,
    hundred: &'static str,
    thousand: &'static str,
    wan: &'static str,
    yi: &'static str,
    omit_one_on_ten: bool,
    omit_one_on_higher: bool,
    use_interior_zero: bool,
}

const JAPANESE_COUNTING: CjkProfile = CjkProfile {
    digits: IDEOGRAPH_DIGITS,
    ten: "十",
    hundred: "百",
    thousand: "千",
    wan: "万",
    yi: "億",
    omit_one_on_ten: true,
    omit_one_on_higher: true,
    use_interior_zero: false,
};
const JAPANESE_LEGAL: CjkProfile = CjkProfile {
    digits: ["零", "壱", "弐", "参", "四", "伍", "六", "七", "八", "九"],
    ten: "拾",
    hundred: "百",
    thousand: "仟",
    wan: "萬",
    yi: "億",
    omit_one_on_ten: true,
    omit_one_on_higher: true,
    use_interior_zero: false,
};
const CHINESE_SIMPLIFIED: CjkProfile = CjkProfile {
    digits: HANJA_DIGITS,
    ten: "十",
    hundred: "百",
    thousand: "千",
    wan: "万",
    yi: "亿",
    omit_one_on_ten: true,
    omit_one_on_higher: false,
    use_interior_zero: true,
};
const CHINESE_LEGAL_SIMPLIFIED: CjkProfile = CjkProfile {
    digits: ["零", "壹", "贰", "叁", "肆", "伍", "陆", "柒", "捌", "玖"],
    ten: "拾",
    hundred: "佰",
    thousand: "仟",
    wan: "万",
    yi: "亿",
    omit_one_on_ten: false,
    omit_one_on_higher: false,
    use_interior_zero: true,
};
const TAIWANESE_TRADITIONAL: CjkProfile = CjkProfile {
    digits: HANJA_DIGITS,
    ten: "十",
    hundred: "百",
    thousand: "千",
    wan: "萬",
    yi: "億",
    omit_one_on_ten: true,
    omit_one_on_higher: false,
    use_interior_zero: true,
};
const TAIWANESE_LEGAL_TRADITIONAL: CjkProfile = CjkProfile {
    digits: ["零", "壹", "貳", "參", "肆", "伍", "陸", "柒", "捌", "玖"],
    ten: "拾",
    hundred: "佰",
    thousand: "仟",
    wan: "萬",
    yi: "億",
    omit_one_on_ten: false,
    omit_one_on_higher: false,
    use_interior_zero: true,
};

const HEBREW_22: [&str; 22] = [
    "א", "ב", "ג", "ד", "ה", "ו", "ז", "ח", "ט", "י", "כ", "ל", "מ", "נ", "ס", "ע", "פ", "צ", "ק",
    "ר", "ש", "ת",
];

const ARABIC_ALPHA_28: [&str; 28] = [
    "أ", "ب", "ت", "ث", "ج", "ح", "خ", "د", "ذ", "ر", "ز", "س", "ش", "ص", "ض", "ط", "ظ", "ع", "غ",
    "ف", "ق", "ك", "ل", "م", "ن", "ه", "و", "ي",
];
const ARABIC_ABJAD_28: [&str; 28] = [
    "أ", "ب", "ج", "د", "ه", "و", "ز", "ح", "ط", "ي", "ك", "ل", "م", "ن", "س", "ع", "ف", "ص", "ق",
    "ر", "ش", "ت", "ث", "خ", "ذ", "ض", "ظ", "غ",
];

const HINDI_VOWELS: [&str; 13] = [
    "अ", "आ", "इ", "ई", "उ", "ऊ", "ऋ", "ए", "ऐ", "ओ", "औ", "अं", "अः",
];
const HINDI_CONSONANTS: [&str; 33] = [
    "क", "ख", "ग", "घ", "ङ", "च", "छ", "ज", "झ", "ञ", "ट", "ठ", "ड", "ढ", "ण", "त", "थ", "द", "ध",
    "न", "प", "फ", "ब", "भ", "म", "य", "र", "ल", "व", "श", "ष", "स", "ह",
];
const HINDI_DIGITS: [&str; 10] = ["०", "१", "२", "३", "४", "५", "६", "७", "८", "९"];
const HINDI_UNDER_100: [&str; 100] = [
    "शून्य",
    "एक",
    "दो",
    "तीन",
    "चार",
    "पाँच",
    "छह",
    "सात",
    "आठ",
    "नौ",
    "दस",
    "ग्यारह",
    "बारह",
    "तेरह",
    "चौदह",
    "पंद्रह",
    "सोलह",
    "सत्रह",
    "अठारह",
    "उन्नीस",
    "बीस",
    "इक्कीस",
    "बाईस",
    "तेईस",
    "चौबीस",
    "पच्चीस",
    "छब्बीस",
    "सत्ताईस",
    "अट्ठाईस",
    "उनतीस",
    "तीस",
    "इकतीस",
    "बत्तीस",
    "तैंतीस",
    "चौंतीस",
    "पैंतीस",
    "छत्तीस",
    "सैंतीस",
    "अड़तीस",
    "उनतालीस",
    "चालीस",
    "इकतालीस",
    "बयालीस",
    "तैंतालीस",
    "चवालीस",
    "पैंतालीस",
    "छयालीस",
    "सैंतालीस",
    "अड़तालीस",
    "उनचास",
    "पचास",
    "इक्यावन",
    "बावन",
    "तिरेपन",
    "चौवन",
    "पचपन",
    "छप्पन",
    "सत्तावन",
    "अट्ठावन",
    "उनसठ",
    "साठ",
    "इकसठ",
    "बासठ",
    "तिरेसठ",
    "चौंसठ",
    "पैंसठ",
    "छियासठ",
    "सड़सठ",
    "अड़सठ",
    "उनहत्तर",
    "सत्तर",
    "इकहत्तर",
    "बहत्तर",
    "तिहत्तर",
    "चौहत्तर",
    "पचहत्तर",
    "छहत्तर",
    "सतहत्तर",
    "अठहत्तर",
    "उनासी",
    "अस्सी",
    "इक्यासी",
    "बयासी",
    "तिरासी",
    "चौरासी",
    "पचासी",
    "छियासी",
    "सत्तासी",
    "अट्ठासी",
    "नवासी",
    "नब्बे",
    "इक्यानवे",
    "बानवे",
    "तिरानवे",
    "चौरानवे",
    "पचानवे",
    "छियानवे",
    "सत्तानवे",
    "अट्ठानवे",
    "निन्यानवे",
];

const THAI_CONSONANTS: [&str; 44] = [
    "ก", "ข", "ฃ", "ค", "ฅ", "ฆ", "ง", "จ", "ฉ", "ช", "ซ", "ฌ", "ญ", "ฎ", "ฏ", "ฐ", "ฑ", "ฒ", "ณ",
    "ด", "ต", "ถ", "ท", "ธ", "น", "บ", "ป", "ผ", "ฝ", "พ", "ฟ", "ภ", "ม", "ย", "ร", "ล", "ว", "ศ",
    "ษ", "ส", "ห", "ฬ", "อ", "ฮ",
];
const THAI_DIGITS: [&str; 10] = ["๐", "๑", "๒", "๓", "๔", "๕", "๖", "๗", "๘", "๙"];

const RUSSIAN_LOWER: [&str; 28] = [
    "а", "б", "в", "г", "д", "е", "ж", "з", "и", "к", "л", "м", "н", "о", "п", "р", "с", "т", "у",
    "ф", "х", "ц", "ч", "ш", "щ", "э", "ю", "я",
];
const RUSSIAN_UPPER: [&str; 28] = [
    "А", "Б", "В", "Г", "Д", "Е", "Ж", "З", "И", "К", "Л", "М", "Н", "О", "П", "Р", "С", "Т", "У",
    "Ф", "Х", "Ц", "Ч", "Ш", "Щ", "Э", "Ю", "Я",
];
const BULGARIAN_LOWER: [&str; 30] = [
    "а", "б", "в", "г", "д", "е", "ж", "з", "и", "й", "к", "л", "м", "н", "о", "п", "р", "с", "т",
    "у", "ф", "х", "ц", "ч", "ш", "щ", "ъ", "ь", "ю", "я",
];

#[cfg(test)]
mod tests;
