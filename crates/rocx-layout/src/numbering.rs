//! OOXML `word/numbering.xml` parser, multilevel counter state machine,
//! numeral/bullet formatters, `lvlOverride`/`lvlRestart` handling, and
//! `IgnoreIndentAsNumberingTabStop` behavior.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rocx_contracts::{PartId, Twips};
use rocx_fonts::{detect_symbol_encoding, remap_symbol_char};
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

impl NumberingResolver {
    /// Parses `word/numbering.xml` (resolved via `REL_TYPE_NUMBERING` or fallback path) and
    /// prepares a fresh story counter resolver.
    #[must_use]
    pub fn from_package(
        pkg: &OoxmlPackage,
        compat: &CompatibilityProfile,
        cascade: &StyleCascade,
    ) -> Self {
        let part = find_numbering_part(pkg);
        let root = part.map(|p| p.root.as_ref());
        let mut resolver = Self::from_root(root, compat, cascade);
        if let Some(p) = part {
            let valid_rels: BTreeSet<String> = pkg
                .relationships()
                .for_owner(Some(&p.part_id))
                .iter()
                .filter(|r| r.target_mode == TargetMode::Internal && r.resolved_target.is_some())
                .map(|r| r.id.clone())
                .collect();
            resolver.numbering_part_id = Some(p.part_id.clone());
            resolver.valid_pic_rel_ids = Some(valid_rels);
        }
        resolver
    }

    /// Parses a [`NumberingResolver`] from an optional `w:numbering` root element.
    #[must_use]
    pub fn from_root(
        numbering_root: Option<&OoxmlElement>,
        compat: &CompatibilityProfile,
        cascade: &StyleCascade,
    ) -> Self {
        let parsed = numbering_root.map(parse_numbering_root).unwrap_or_default();
        let mut style_links = BTreeMap::new();
        for (abs_id, def) in &parsed.abstract_nums {
            if let Some(ref sl) = def.style_link {
                style_links
                    .entry(sl.clone())
                    .or_insert_with(|| abs_id.clone());
            }
        }
        Self {
            abstract_nums: parsed.abstract_nums,
            nums: parsed.nums,
            pic_bullets: parsed.pic_bullets,
            style_links,
            numbering_part_id: PartId::new("word/numbering.xml").ok(),
            valid_pic_rel_ids: None,
            compat: *compat,
            cascade: cascade.clone(),
            counters: BTreeMap::new(),
            initialized: BTreeMap::new(),
            restarted_overrides: BTreeSet::new(),
        }
    }

    /// Resets all running list counters back to initial uninitialized state.
    pub fn reset(&mut self) {
        self.counters.clear();
        self.initialized.clear();
        self.restarted_overrides.clear();
    }

    /// Saves a snapshot of current counter state.
    #[must_use]
    pub fn snapshot(&self) -> NumberingCounterSnapshot {
        NumberingCounterSnapshot {
            counters: self.counters.clone(),
            initialized: self.initialized.clone(),
            restarted_overrides: self.restarted_overrides.clone(),
        }
    }

    /// Restores counter state from a previous [`NumberingCounterSnapshot`].
    pub fn restore(&mut self, snapshot: NumberingCounterSnapshot) {
        self.counters = snapshot.counters;
        self.initialized = snapshot.initialized;
        self.restarted_overrides = snapshot.restarted_overrides;
    }

    /// Returns the [`MultiLevelType`] for `num_id`, following `w:numStyleLink`/`w:styleLink`.
    #[must_use]
    pub fn multi_level_type(&self, num_id: &str) -> Option<MultiLevelType> {
        let num = self.nums.get(num_id)?;
        let abs = self.follow_style_links(&num.abstract_num_id)?;
        Some(abs.multi_level_type)
    }

    /// Resolves `(abstractNumId, NumberingLevel)` for `(num_id, ilvl)`, following
    /// `w:numStyleLink`/`w:styleLink` delegation, `w:multiLevelType="singleLevel"` fallback,
    /// and `w:lvlOverride` replacements.
    #[must_use]
    pub fn resolve_level(&self, num_id: &str, ilvl: u8) -> Option<(&str, &NumberingLevel)> {
        self.resolve_level_effective(num_id, ilvl)
            .map(|(abs_id, lvl, _, _)| (abs_id, lvl))
    }

    fn resolve_level_effective(
        &self,
        num_id: &str,
        ilvl: u8,
    ) -> Option<(&str, &NumberingLevel, MultiLevelType, u8)> {
        if ilvl > 8 || num_id.is_empty() || num_id == "0" || num_id.len() > MAX_STYLE_ID_LEN {
            return None;
        }
        let num = self.nums.get(num_id)?;
        let abstract_def = self.follow_style_links(&num.abstract_num_id)?;
        if let Some(ov) = num.overrides.get(&ilvl)
            && let Some(ref replaced) = ov.level
        {
            return Some((
                &abstract_def.abstract_num_id,
                replaced,
                abstract_def.multi_level_type,
                ilvl,
            ));
        }
        if let Some(level) = abstract_def.levels.get(&ilvl) {
            return Some((
                &abstract_def.abstract_num_id,
                level,
                abstract_def.multi_level_type,
                ilvl,
            ));
        }
        if abstract_def.multi_level_type == MultiLevelType::SingleLevel && ilvl > 0 {
            if let Some(ov0) = num.overrides.get(&0)
                && let Some(ref replaced0) = ov0.level
            {
                return Some((
                    &abstract_def.abstract_num_id,
                    replaced0,
                    MultiLevelType::SingleLevel,
                    0,
                ));
            }
            if let Some(level0) = abstract_def.levels.get(&0) {
                return Some((
                    &abstract_def.abstract_num_id,
                    level0,
                    MultiLevelType::SingleLevel,
                    0,
                ));
            }
        }
        None
    }

    /// Advances counters for `(num_id, ilvl)` using document defaults as marker base style.
    pub fn advance(&mut self, num_id: &str, ilvl: u8) -> Option<ResolvedListItem> {
        let base_run = self.cascade.doc_defaults_run_style();
        self.advance_with_inherited(num_id, ilvl, &base_run)
    }

    /// Advances counters for `(num_id, ilvl)` and resolves the marker run style on top of
    /// `inherited_mark`.
    pub fn advance_with_inherited(
        &mut self,
        num_id: &str,
        ilvl: u8,
        inherited_mark: &ResolvedRunStyle,
    ) -> Option<ResolvedListItem> {
        let (abstract_id, level, multi_level_type, eff_ilvl) = {
            let (abs_id, lvl, mlt, eff) = self.resolve_level_effective(num_id, ilvl)?;
            (abs_id.to_owned(), lvl.clone(), mlt, eff)
        };

        let starts = self.effective_starts_for_num(num_id);
        let formats = self.effective_formats_for_num(num_id);
        let custom_formats = self.effective_custom_formats_for_num(num_id);
        let has_start_override = self
            .nums
            .get(num_id)
            .and_then(|n| n.overrides.get(&eff_ilvl))
            .is_some_and(|ov| ov.start_override.is_some());

        self.ensure_counter_slots(&abstract_id);

        if has_start_override
            && self.restarted_overrides.insert((num_id.to_owned(), eff_ilvl))
            && let Some(init) = self.initialized.get_mut(&abstract_id)
        {
            init[usize::from(eff_ilvl)] = false;
        }

        self.restart_deeper_levels(&abstract_id, num_id, eff_ilvl);
        self.count_skipped_parents(&abstract_id, eff_ilvl, &starts);

        let idx = usize::from(eff_ilvl);
        let counters_vec = self.counters.get_mut(&abstract_id)?;
        let init_vec = self.initialized.get_mut(&abstract_id)?;
        if !init_vec[idx] {
            counters_vec[idx] = starts[idx];
            init_vec[idx] = true;
        } else {
            counters_vec[idx] = counters_vec[idx].saturating_add(1).min(MAX_LIST_VALUE);
        }

        let counters_snapshot = *counters_vec;
        let init_snapshot = *init_vec;
        let mut expand_counters = counters_snapshot;
        for (i, is_init) in init_snapshot.iter().enumerate() {
            if !*is_init {
                expand_counters[i] = starts[i];
            }
        }

        let marker_run_style =
            self.cascade
                .resolve_run_with_props(inherited_mark, None, &level.r_pr);
        let pic_bullet = self.resolve_pic_bullet(&level);
        let marker_text = if pic_bullet.is_some() || level.vanish {
            String::new()
        } else {
            format_marker_text(
                &level,
                &expand_counters,
                &formats,
                &custom_formats,
                &marker_run_style,
            )
        };
        let uses_indent_tab_stop = level.suff == NumberingSuffix::Tab
            && !self
                .compat
                .applies(CompatibilityRule::IgnoreIndentAsNumberingTabStop);
        let explicit_numbering_tab_stop_pt = compute_explicit_numbering_tab_stop(&level);
        let numbering_tab_stop_pt = compute_numbering_tab_stop(&level, uses_indent_tab_stop);

        Some(ResolvedListItem {
            num_id: num_id.to_owned(),
            abstract_num_id: abstract_id,
            ilvl: eff_ilvl,
            num_fmt: level.num_fmt,
            multi_level_type,
            marker_text,
            ordinal: (level.num_fmt != NumberFormat::Bullet
                && level.num_fmt != NumberFormat::None
                && pic_bullet.is_none())
            .then_some(counters_snapshot[idx]),
            pic_bullet,
            marker_align: level.lvl_jc,
            suffix: level.suff,
            indent: level.indent,
            uses_indent_tab_stop,
            numbering_tab_stop_pt,
            explicit_numbering_tab_stop_pt,
            marker_run_style,
            counters: counters_snapshot,
            p_style: level.p_style,
        })
    }

    fn resolve_pic_bullet(&self, level: &NumberingLevel) -> Option<ResolvedPicBullet> {
        let pb_id = level.pic_bullet_id.as_deref()?;
        let def = self.pic_bullets.get(pb_id)?;
        let part_id = self.numbering_part_id.as_ref()?.clone();
        if let Some(ref valid_rels) = self.valid_pic_rel_ids
            && !valid_rels.contains(&def.rel_id)
        {
            return None;
        }
        Some(ResolvedPicBullet {
            numbering_part_id: part_id,
            rel_id: Arc::from(def.rel_id.as_str()),
            width_pt: def.width_pt,
            height_pt: def.height_pt,
        })
    }

    fn follow_style_links<'a>(&'a self, abstract_num_id: &str) -> Option<&'a AbstractNumDef> {
        let mut current = self.abstract_nums.get(abstract_num_id)?;
        let mut visited = BTreeSet::new();
        for _ in 0..MAX_NUM_STYLE_LINK_HOPS {
            if !visited.insert(current.abstract_num_id.clone()) {
                return None;
            }
            if let Some(ref style_id) = current.num_style_link {
                current = self.resolve_abstract_by_style_id(style_id)?;
                continue;
            }
            if current.levels.is_empty()
                && let Some(ref style_id) = current.style_link
                && let Some(next) = self.resolve_abstract_by_style_id(style_id)
                && next.abstract_num_id != current.abstract_num_id
            {
                current = next;
                continue;
            }
            return Some(current);
        }
        None
    }

    fn resolve_abstract_by_style_id(&self, style_id: &str) -> Option<&AbstractNumDef> {
        if let Some(linked_num_id) = self.cascade.style_num_id(style_id)
            && let Some(linked_num) = self.nums.get(linked_num_id)
            && let Some(abs) = self.abstract_nums.get(&linked_num.abstract_num_id)
        {
            return Some(abs);
        }
        let mut cur = Some(style_id);
        let mut seen = BTreeSet::new();
        for _ in 0..MAX_NUM_STYLE_LINK_HOPS {
            let sid = cur?;
            if !seen.insert(sid) {
                break;
            }
            if let Some(abs_id) = self.style_links.get(sid)
                && let Some(abs) = self.abstract_nums.get(abs_id)
            {
                return Some(abs);
            }
            cur = self.cascade.style_based_on(sid);
        }
        None
    }

    fn ensure_counter_slots(&mut self, abstract_id: &str) {
        if !self.counters.contains_key(abstract_id) {
            self.counters.insert(abstract_id.to_owned(), [0; 9]);
        }
        if !self.initialized.contains_key(abstract_id) {
            self.initialized.insert(abstract_id.to_owned(), [false; 9]);
        }
    }

    fn effective_starts_for_num(&self, num_id: &str) -> [u32; 9] {
        let mut starts = [1u32; 9];
        let num = self.nums.get(num_id);
        for (i, slot) in starts.iter_mut().enumerate() {
            let ilvl = i as u8;
            if let Some((_, lvl)) = self.resolve_level(num_id, ilvl) {
                let ov = num.and_then(|n| n.overrides.get(&ilvl));
                *slot = match ov {
                    Some(o) if o.level_has_explicit_start => {
                        o.level.as_ref().map_or(lvl.start, |l| l.start)
                    }
                    Some(o) => o.start_override.unwrap_or(lvl.start),
                    None => lvl.start,
                };
            }
        }
        starts
    }

    fn effective_formats_for_num(&self, num_id: &str) -> [NumberFormat; 9] {
        let mut formats = [NumberFormat::Decimal; 9];
        for (i, slot) in formats.iter_mut().enumerate() {
            if let Some((_, lvl)) = self.resolve_level(num_id, i as u8) {
                *slot = lvl.num_fmt;
            }
        }
        formats
    }

    fn effective_custom_formats_for_num(&self, num_id: &str) -> [Option<String>; 9] {
        let mut out: [Option<String>; 9] = Default::default();
        for (i, slot) in out.iter_mut().enumerate() {
            if let Some((_, lvl)) = self.resolve_level(num_id, i as u8) {
                *slot = lvl.num_fmt_custom.clone();
            }
        }
        out
    }

    fn restart_deeper_levels(&mut self, abstract_id: &str, num_id: &str, ilvl: u8) {
        let mut triggers = [false; 9];
        for deeper in (ilvl + 1)..=8 {
            if let Some((_, deeper_lvl)) = self.resolve_level(num_id, deeper)
                && let Some(trigger_ilvl) = lvl_restart_trigger_ilvl(deeper, deeper_lvl.lvl_restart)
                && ilvl <= trigger_ilvl
            {
                triggers[usize::from(deeper)] = true;
            }
        }
        if let Some(init_vec) = self.initialized.get_mut(abstract_id) {
            for (i, should_reset) in triggers.iter().enumerate() {
                if *should_reset {
                    init_vec[i] = false;
                }
            }
        }
    }

    fn count_skipped_parents(&mut self, abstract_id: &str, ilvl: u8, starts: &[u32; 9]) {
        let Some(counters_vec) = self.counters.get_mut(abstract_id) else {
            return;
        };
        let Some(init_vec) = self.initialized.get_mut(abstract_id) else {
            return;
        };
        for parent in 0..usize::from(ilvl) {
            if !init_vec[parent] {
                counters_vec[parent] = starts[parent];
                init_vec[parent] = true;
            }
        }
    }
}

fn find_numbering_part(pkg: &OoxmlPackage) -> Option<&rocx_store::OoxmlPart> {
    let main_id = pkg.main_part_id();
    for rel in pkg.relationships().for_owner(Some(main_id)) {
        if rel.rel_type == REL_TYPE_NUMBERING
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && let Some(part) = pkg.part(target)
        {
            return Some(part);
        }
    }
    let fallback = PartId::new("word/numbering.xml").ok()?;
    pkg.part(&fallback)
}

#[derive(Debug, Default)]
struct ParsedNumberingRoot {
    abstract_nums: BTreeMap<String, AbstractNumDef>,
    nums: BTreeMap<String, NumDef>,
    pic_bullets: BTreeMap<String, NumPicBulletDef>,
}

fn parse_numbering_root(root: &OoxmlElement) -> ParsedNumberingRoot {
    let mut parsed = ParsedNumberingRoot::default();
    if !root.is_wml("numbering") {
        return parsed;
    }

    for node in &root.children {
        let Some(elem) = node.as_element() else {
            continue;
        };
        if elem.is_wml("numPicBullet") && parsed.pic_bullets.len() < MAX_NUMBERING_DEFINITIONS {
            if let Some(pb) = parse_num_pic_bullet(elem) {
                parsed.pic_bullets.insert(pb.id.clone(), pb);
            }
        } else if elem.is_wml("abstractNum")
            && parsed.abstract_nums.len() < MAX_NUMBERING_DEFINITIONS
        {
            if let Some(def) = parse_abstract_num(elem) {
                parsed.abstract_nums.insert(def.abstract_num_id.clone(), def);
            }
        } else if elem.is_wml("num")
            && parsed.nums.len() < MAX_NUMBERING_DEFINITIONS
            && let Some(def) = parse_num_def(elem)
        {
            parsed.nums.insert(def.num_id.clone(), def);
        }
    }

    parsed
}

fn parse_num_pic_bullet(elem: &OoxmlElement) -> Option<NumPicBulletDef> {
    let id = elem
        .wml_attr("numPicBulletId")
        .or_else(|| attr_str(elem, "numPicBulletId"))?
        .trim()
        .to_owned();
    if id.is_empty() || id.len() > MAX_STYLE_ID_LEN {
        return None;
    }

    if let Some(pict) = find_wml_child(elem, "pict")
        && let Some(imagedata) = find_descendant_named(pict, "imagedata")
        && let Some(rel_id) = any_rel_attr(imagedata)
        && !rel_id.is_empty()
        && rel_id.len() <= MAX_STYLE_ID_LEN
    {
        let (width_pt, height_pt) = find_descendant_named(pict, "shape")
            .or_else(|| find_descendant_named(pict, "rect"))
            .or_else(|| find_descendant_named(pict, "oval"))
            .and_then(|s| attr_str(s, "style"))
            .map(parse_vml_pic_bullet_size)
            .unwrap_or((None, None));
        return Some(NumPicBulletDef {
            id,
            rel_id: rel_id.to_owned(),
            width_pt,
            height_pt,
        });
    }

    if let Some(drawing) = find_wml_child(elem, "drawing")
        && let Some(blip) = find_descendant_named(drawing, "blip")
        && let Some(rel_id) = find_svg_blip_rel_id(blip)
            .or_else(|| attr_str(blip, "embed").map(str::to_owned))
            .filter(|s| !s.is_empty() && s.len() <= MAX_STYLE_ID_LEN)
    {
        let extent = find_descendant_named(drawing, "extent");
        let width_pt = attr_opt_i64(extent, "cx")
            .filter(|&v| v > 0)
            .map(|v| emu_i64_to_pt(v).clamp(1.0, MAX_DRAWING_EXTENT_PT));
        let height_pt = attr_opt_i64(extent, "cy")
            .filter(|&v| v > 0)
            .map(|v| emu_i64_to_pt(v).clamp(1.0, MAX_DRAWING_EXTENT_PT));
        return Some(NumPicBulletDef {
            id,
            rel_id,
            width_pt,
            height_pt,
        });
    }

    None
}

fn parse_vml_pic_bullet_size(style: &str) -> (Option<f64>, Option<f64>) {
    let props = parse_css_props(style);
    let w = props
        .get("width")
        .and_then(|v| parse_css_length_pt(v))
        .filter(|&v| v > 0.0)
        .map(|v| v.clamp(1.0, MAX_DRAWING_EXTENT_PT));
    let h = props
        .get("height")
        .and_then(|v| parse_css_length_pt(v))
        .filter(|&v| v > 0.0)
        .map(|v| v.clamp(1.0, MAX_DRAWING_EXTENT_PT));
    (w, h)
}

fn parse_abstract_num(elem: &OoxmlElement) -> Option<AbstractNumDef> {
    let id = elem.wml_attr("abstractNumId")?.to_owned();
    if id.is_empty() || id.len() > MAX_STYLE_ID_LEN {
        return None;
    }
    let multi_level_type = find_wml_child(elem, "multiLevelType")
        .and_then(|e| e.wml_attr("val"))
        .map_or(MultiLevelType::Multilevel, MultiLevelType::from_wml);
    let num_style_link = find_wml_child(elem, "numStyleLink")
        .and_then(|e| e.wml_attr("val"))
        .filter(|s| !s.is_empty() && s.len() <= MAX_STYLE_ID_LEN)
        .map(str::to_owned);
    let style_link = find_wml_child(elem, "styleLink")
        .and_then(|e| e.wml_attr("val"))
        .filter(|s| !s.is_empty() && s.len() <= MAX_STYLE_ID_LEN)
        .map(str::to_owned);

    let mut levels = BTreeMap::new();
    for node in &elem.children {
        let Some(child) = node.as_element() else {
            continue;
        };
        if child.is_wml("lvl")
            && let Some((lvl, _)) = parse_lvl_element(child)
        {
            levels.insert(lvl.ilvl, lvl);
        }
    }

    Some(AbstractNumDef {
        abstract_num_id: id,
        multi_level_type,
        levels,
        num_style_link,
        style_link,
    })
}

fn parse_num_def(elem: &OoxmlElement) -> Option<NumDef> {
    let num_id = elem.wml_attr("numId")?.to_owned();
    if num_id.is_empty() || num_id.len() > MAX_STYLE_ID_LEN {
        return None;
    }
    let abstract_num_id = find_wml_child(elem, "abstractNumId")
        .and_then(|e| e.wml_attr("val"))?
        .to_owned();
    if abstract_num_id.is_empty() || abstract_num_id.len() > MAX_STYLE_ID_LEN {
        return None;
    }

    let mut overrides = BTreeMap::new();
    for node in &elem.children {
        let Some(ov_elem) = node.as_element() else {
            continue;
        };
        if !ov_elem.is_wml("lvlOverride") || overrides.len() >= MAX_LVL_OVERRIDES {
            continue;
        }
        let Some(ilvl) = ov_elem
            .wml_attr("ilvl")
            .and_then(|v| v.parse::<u8>().ok())
            .filter(|&v| v <= 8)
        else {
            continue;
        };
        let start_override = find_wml_child(ov_elem, "startOverride")
            .and_then(|e| e.wml_attr("val"))
            .and_then(|v| v.parse::<u32>().ok())
            .map(|v| v.min(MAX_LIST_VALUE));
        let (mut level, level_has_explicit_start) =
            match find_wml_child(ov_elem, "lvl").and_then(parse_lvl_element) {
                Some((lvl, explicit)) => (Some(lvl), explicit),
                None => (None, false),
            };
        if !level_has_explicit_start
            && let Some(so) = start_override
            && let Some(ref mut lvl) = level
        {
            lvl.start = so;
        }
        overrides.insert(
            ilvl,
            LevelOverride {
                start_override,
                level,
                level_has_explicit_start,
            },
        );
    }

    Some(NumDef {
        num_id,
        abstract_num_id,
        overrides,
    })
}

fn parse_lvl_element(elem: &OoxmlElement) -> Option<(NumberingLevel, bool)> {
    let ilvl = elem
        .wml_attr("ilvl")
        .and_then(|v| v.parse::<u8>().ok())
        .filter(|&v| v <= 8)?;

    let explicit_start = find_wml_child(elem, "start")
        .and_then(|e| e.wml_attr("val"))
        .and_then(|v| v.parse::<u32>().ok())
        .map(|v| v.min(MAX_LIST_VALUE));
    let has_explicit_start = explicit_start.is_some();
    let start = explicit_start.unwrap_or(1);

    let num_fmt_elem = find_wml_child(elem, "numFmt");
    let num_fmt = num_fmt_elem
        .and_then(|e| e.wml_attr("val"))
        .map_or(NumberFormat::Decimal, NumberFormat::from_wml);
    let num_fmt_custom = num_fmt_elem
        .and_then(|e| e.wml_attr("format"))
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(MAX_LVL_TEXT_LENGTH).collect());

    let lvl_text_elem = find_wml_child(elem, "lvlText");
    let lvl_text_null = lvl_text_elem
        .and_then(|e| e.wml_attr("null"))
        .is_some_and(on_off_str);
    let lvl_text = if lvl_text_null {
        String::new()
    } else {
        lvl_text_elem
            .and_then(|e| e.wml_attr("val"))
            .map(|s| s.chars().take(MAX_LVL_TEXT_LENGTH).collect())
            .unwrap_or_default()
    };

    let lvl_jc = find_wml_child(elem, "lvlJc")
        .and_then(|e| e.wml_attr("val"))
        .map_or(ListMarkerAlign::Left, ListMarkerAlign::from_wml);

    let suff = find_wml_child(elem, "suff")
        .and_then(|e| e.wml_attr("val"))
        .map_or(NumberingSuffix::Tab, NumberingSuffix::from_wml);

    let lvl_restart = find_wml_child(elem, "lvlRestart")
        .and_then(|e| e.wml_attr("val"))
        .and_then(|v| v.parse::<u32>().ok());

    let is_lgl =
        find_wml_child(elem, "isLgl").is_some_and(|e| e.wml_attr("val").is_none_or(on_off_str));

    let p_style = find_wml_child(elem, "pStyle")
        .and_then(|e| e.wml_attr("val"))
        .filter(|s| !s.is_empty() && s.len() <= MAX_STYLE_ID_LEN)
        .map(str::to_owned);

    let pic_bullet_id = find_wml_child(elem, "lvlPicBulletId")
        .and_then(|e| e.wml_attr("val"))
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= MAX_STYLE_ID_LEN)
        .map(str::to_owned);

    let legacy = find_wml_child(elem, "legacy").map(parse_legacy_element);

    let p_pr = find_wml_child(elem, "pPr");
    let mut indent = parse_level_indent(p_pr);
    let mut tabs: Vec<ResolvedTabStop> = p_pr
        .and_then(|p| find_wml_child(p, "tabs"))
        .map(|t| {
            parse_tabs_element(t)
                .into_iter()
                .filter(|tab| tab.alignment != TabStopAlignment::Clear)
                .map(|tab| ResolvedTabStop {
                    position_pt: Twips(tab.position_twips).to_points().value(),
                    alignment: tab.alignment,
                    leader: tab.leader,
                })
                .collect()
        })
        .unwrap_or_default();

    if let Some(leg) = legacy
        && leg.legacy
    {
        apply_legacy_fallbacks(leg, suff, &mut indent, &mut tabs);
    }

    let r_pr = find_wml_child(elem, "rPr")
        .map(|r| extract_simple_wml_props(r, &["rPrChange"]))
        .unwrap_or_default();
    let vanish = r_pr_is_vanish(&r_pr);

    Some((
        NumberingLevel {
            ilvl,
            start,
            num_fmt,
            num_fmt_custom,
            lvl_text,
            lvl_jc,
            suff,
            lvl_restart,
            is_lgl,
            p_style,
            pic_bullet_id,
            legacy,
            indent,
            tabs,
            r_pr,
            vanish,
        },
        has_explicit_start,
    ))
}

fn parse_legacy_element(elem: &OoxmlElement) -> LegacyNumberingSpec {
    let legacy = elem.wml_attr("legacy").is_some_and(on_off_str);
    let legacy_space_pt = elem
        .wml_attr("legacySpace")
        .and_then(parse_twips_measure)
        .filter(|&v| v >= 0)
        .map_or(0.0, |tw| {
            clamp_pt(Twips(tw).to_points().value()).min(MAX_LEVEL_INDENT_PT)
        });
    let legacy_indent_pt = elem
        .wml_attr("legacyIndent")
        .and_then(parse_twips_measure)
        .map_or(0.0, |tw| {
            clamp_signed_pt(Twips(tw).to_points().value())
                .clamp(-MAX_LEVEL_INDENT_PT, MAX_LEVEL_INDENT_PT)
        });
    LegacyNumberingSpec {
        legacy,
        legacy_space_pt,
        legacy_indent_pt,
    }
}

fn apply_legacy_fallbacks(
    leg: LegacyNumberingSpec,
    suff: NumberingSuffix,
    indent: &mut NumberingLevelIndent,
    tabs: &mut Vec<ResolvedTabStop>,
) {
    if !indent.stated_left && !indent.stated_first_line_offset {
        indent.left_pt = (leg.legacy_indent_pt + leg.legacy_space_pt)
            .clamp(-MAX_LEVEL_INDENT_PT, MAX_LEVEL_INDENT_PT);
        indent.stated_left = true;
        if leg.legacy_space_pt > 0.0 {
            indent.hanging_pt = leg.legacy_space_pt.min(MAX_LEVEL_INDENT_PT);
            indent.stated_first_line_offset = true;
        }
    }
    if tabs.is_empty() && suff == NumberingSuffix::Tab && leg.legacy_space_pt > 0.0 {
        let pos = if indent.stated_left {
            indent.left_pt
        } else {
            (leg.legacy_indent_pt + leg.legacy_space_pt)
                .clamp(0.0, MAX_LEVEL_INDENT_PT)
        };
        if pos > 0.0 {
            tabs.push(ResolvedTabStop {
                position_pt: pos,
                alignment: TabStopAlignment::Left,
                leader: TabStopLeader::None,
            });
        }
    }
}

fn parse_level_indent(p_pr: Option<&OoxmlElement>) -> NumberingLevelIndent {
    let Some(ind) = p_pr.and_then(|p| find_wml_child(p, "ind")) else {
        return NumberingLevelIndent::default();
    };
    let left_raw = ind
        .wml_attr("left")
        .or_else(|| ind.wml_attr("start"))
        .and_then(parse_twips_measure);
    let right_raw = ind
        .wml_attr("right")
        .or_else(|| ind.wml_attr("end"))
        .and_then(parse_twips_measure);
    let hanging_raw = ind
        .wml_attr("hanging")
        .and_then(parse_twips_measure)
        .filter(|&v| v >= 0);
    let first_line_raw = ind.wml_attr("firstLine").and_then(parse_twips_measure);

    NumberingLevelIndent {
        left_pt: left_raw.map_or(0.0, |tw| {
            clamp_signed_pt(Twips(tw).to_points().value())
                .clamp(-MAX_LEVEL_INDENT_PT, MAX_LEVEL_INDENT_PT)
        }),
        right_pt: right_raw.map_or(0.0, |tw| {
            clamp_signed_pt(Twips(tw).to_points().value())
                .clamp(-MAX_LEVEL_INDENT_PT, MAX_LEVEL_INDENT_PT)
        }),
        hanging_pt: hanging_raw.map_or(0.0, |tw| {
            clamp_pt(Twips(tw).to_points().value()).min(MAX_LEVEL_INDENT_PT)
        }),
        first_line_pt: first_line_raw.map_or(0.0, |tw| {
            clamp_signed_pt(Twips(tw).to_points().value())
                .clamp(-MAX_LEVEL_INDENT_PT, MAX_LEVEL_INDENT_PT)
        }),
        stated_left: left_raw.is_some(),
        stated_right: right_raw.is_some(),
        stated_first_line_offset: hanging_raw.is_some() || first_line_raw.is_some(),
    }
}

fn r_pr_is_vanish(r_pr: &[OoxmlProperty]) -> bool {
    let mut vanish = false;
    for prop in r_pr {
        if prop.local_name == "vanish" {
            vanish = prop.attributes.get("val").is_none_or(|v| on_off_str(v));
        }
    }
    vanish
}

fn lvl_restart_trigger_ilvl(target_ilvl: u8, lvl_restart: Option<u32>) -> Option<u8> {
    match lvl_restart {
        Some(0) => None,
        None => target_ilvl.checked_sub(1),
        Some(trigger_one_based) => {
            let trigger = trigger_one_based.saturating_sub(1);
            if trigger >= u32::from(target_ilvl) {
                None
            } else {
                Some(trigger as u8)
            }
        }
    }
}

fn format_marker_text(
    level: &NumberingLevel,
    counters: &[u32; 9],
    formats: &[NumberFormat; 9],
    custom_formats: &[Option<String>; 9],
    marker_run_style: &ResolvedRunStyle,
) -> String {
    if level.vanish {
        return String::new();
    }
    if level.num_fmt == NumberFormat::Bullet && !contains_level_placeholder(&level.lvl_text) {
        let mapped = remap_bullet_text(&level.lvl_text, marker_run_style.font_family.as_deref());
        return mapped.chars().take(MAX_MARKER_TEXT_LENGTH).collect();
    }
    let effective_formats = if level.is_lgl {
        let mut out = *formats;
        for fmt in &mut out {
            if *fmt != NumberFormat::Bullet && *fmt != NumberFormat::None {
                *fmt = NumberFormat::Decimal;
            }
        }
        out
    } else {
        *formats
    };
    let empty_customs: [Option<String>; 9] = Default::default();
    let effective_customs = if level.is_lgl {
        &empty_customs
    } else {
        custom_formats
    };
    expand_lvl_text(
        &level.lvl_text,
        counters,
        &effective_formats,
        effective_customs,
    )
}

fn contains_level_placeholder(lvl_text: &str) -> bool {
    let bytes = lvl_text.as_bytes();
    bytes
        .windows(2)
        .any(|w| w[0] == b'%' && (b'1'..=b'9').contains(&w[1]))
}

fn remap_bullet_text(lvl_text: &str, font_family: Option<&str>) -> String {
    let Some(family) = font_family else {
        return lvl_text.to_owned();
    };
    let Some(encoding) = detect_symbol_encoding(family) else {
        return lvl_text.to_owned();
    };
    lvl_text
        .chars()
        .map(|ch| remap_symbol_char(encoding, ch))
        .collect()
}

fn expand_lvl_text(
    lvl_text: &str,
    counters: &[u32; 9],
    formats: &[NumberFormat; 9],
    custom_formats: &[Option<String>; 9],
) -> String {
    let mut out = String::new();
    let mut chars = lvl_text.chars().peekable();
    while let Some(ch) = chars.next() {
        if out.chars().count() >= MAX_MARKER_TEXT_LENGTH {
            break;
        }
        if ch == '%'
            && let Some(&next) = chars.peek()
            && ('1'..='9').contains(&next)
        {
            chars.next();
            let lvl = (next as usize) - ('1' as usize);
            let fmt = formats[lvl];
            let piece = if fmt == NumberFormat::Bullet {
                String::new()
            } else {
                fmt.format_value_with_custom(counters[lvl], custom_formats[lvl].as_deref())
            };
            for g in piece.chars() {
                if out.chars().count() >= MAX_MARKER_TEXT_LENGTH {
                    break;
                }
                out.push(g);
            }
            continue;
        }
        out.push(ch);
    }
    out
}

fn compute_explicit_numbering_tab_stop(level: &NumberingLevel) -> Option<f64> {
    if level.suff != NumberingSuffix::Tab {
        return None;
    }
    let explicit_stops = level
        .tabs
        .iter()
        .filter(|t| !matches!(t.alignment, TabStopAlignment::Clear | TabStopAlignment::Bar))
        .map(|t| t.position_pt);

    if level.indent.hanging_pt > 0.0 {
        let slot_start = level.indent.left_pt - level.indent.hanging_pt;
        explicit_stops
            .filter(|&pos| pos > slot_start)
            .min_by(f64::total_cmp)
    } else {
        explicit_stops.min_by(f64::total_cmp)
    }
}

fn compute_numbering_tab_stop(level: &NumberingLevel, uses_indent_tab_stop: bool) -> Option<f64> {
    if level.suff != NumberingSuffix::Tab {
        return None;
    }
    let explicit_stops = level
        .tabs
        .iter()
        .filter(|t| !matches!(t.alignment, TabStopAlignment::Clear | TabStopAlignment::Bar))
        .map(|t| t.position_pt);

    if level.indent.hanging_pt > 0.0 {
        let slot_start = level.indent.left_pt - level.indent.hanging_pt;
        let nearest_past_slot = explicit_stops
            .filter(|&pos| pos > slot_start)
            .min_by(f64::total_cmp);
        if uses_indent_tab_stop {
            return Some(match nearest_past_slot {
                Some(pos) if pos < level.indent.left_pt => pos,
                _ => level.indent.left_pt,
            });
        }
        return nearest_past_slot;
    }

    explicit_stops.min_by(f64::total_cmp)
}

fn format_upper_roman(value: u32) -> String {
    const ROMAN_TABLE: &[(u32, &str)] = &[
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut n = value.clamp(1, 3999);
    let mut out = String::new();
    for &(unit, glyph) in ROMAN_TABLE {
        while n >= unit {
            out.push_str(glyph);
            n -= unit;
            if out.len() >= MAX_MARKER_TEXT_LENGTH {
                return out;
            }
        }
    }
    if out.is_empty() { "I".to_owned() } else { out }
}

fn format_upper_letter(value: u32) -> String {
    let mut n = value;
    if n == 0 {
        return "A".to_owned();
    }
    let mut buf = Vec::with_capacity(8);
    while n > 0 && buf.len() < 8 {
        n -= 1;
        buf.push((b'A' + (n % 26) as u8) as char);
        n /= 26;
    }
    buf.into_iter().rev().collect()
}

fn format_ordinal(n: u32) -> String {
    let tens = n % 100;
    let suffix = if (11..=13).contains(&tens) {
        "th"
    } else {
        match n % 10 {
            1 => "st",
            2 => "nd",
            3 => "rd",
            _ => "th",
        }
    };
    format!("{n}{suffix}")
}

fn format_chicago(value: u32) -> String {
    const GLYPHS: [&str; 4] = ["*", "†", "‡", "§"];
    if value == 0 {
        return GLYPHS[0].to_owned();
    }
    let idx = ((value - 1) % 4) as usize;
    let repeat = (((value - 1) / 4) + 1).min(8) as usize;
    GLYPHS[idx].repeat(repeat)
}

fn cardinal_words(n: u32) -> String {
    const ONES: [&str; 20] = [
        "zero",
        "one",
        "two",
        "three",
        "four",
        "five",
        "six",
        "seven",
        "eight",
        "nine",
        "ten",
        "eleven",
        "twelve",
        "thirteen",
        "fourteen",
        "fifteen",
        "sixteen",
        "seventeen",
        "eighteen",
        "nineteen",
    ];
    const TENS: [&str; 10] = [
        "", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
    ];
    if n < 20 {
        return ONES[n as usize].to_owned();
    }
    if n < 100 {
        let rest = n % 10;
        let head = TENS[(n / 10) as usize];
        return if rest == 0 {
            head.to_owned()
        } else {
            format!("{head}-{}", ONES[rest as usize])
        };
    }
    if n < 1000 {
        let rest = n % 100;
        let head = format!("{} hundred", ONES[(n / 100) as usize]);
        return if rest == 0 {
            head
        } else {
            format!("{head} {}", cardinal_words(rest))
        };
    }
    let rest = n % 1000;
    let head = format!("{} thousand", cardinal_words(n / 1000));
    if rest == 0 {
        head
    } else {
        format!("{head} {}", cardinal_words(rest))
    }
}

fn format_ordinal_text(n: u32) -> String {
    let words = cardinal_words(n);
    let cut = words.rfind([' ', '-']).map_or(0, |idx| idx + 1);
    let head = &words[..cut];
    let tail = &words[cut..];
    let ord_tail = match tail {
        "zero" => "zeroth".to_owned(),
        "one" => "first".to_owned(),
        "two" => "second".to_owned(),
        "three" => "third".to_owned(),
        "five" => "fifth".to_owned(),
        "eight" => "eighth".to_owned(),
        "nine" => "ninth".to_owned(),
        "twelve" => "twelfth".to_owned(),
        _ if tail.ends_with('y') => format!("{}ieth", &tail[..tail.len() - 1]),
        _ => format!("{tail}th"),
    };
    capitalize(&format!("{head}{ord_tail}"))
}

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(first) => {
            let mut out = first.to_uppercase().to_string();
            out.push_str(chars.as_str());
            out
        }
    }
}

const HANGUL_DIGITS: [&str; 10] = ["영", "일", "이", "삼", "사", "오", "육", "칠", "팔", "구"];
const HANJA_DIGITS: [&str; 10] = ["零", "一", "二", "三", "四", "五", "六", "七", "八", "九"];
const SINO_DIGITS: [&str; 10] = ["", "일", "이", "삼", "사", "오", "육", "칠", "팔", "구"];

fn format_ganada(value: u32) -> String {
    if value == 0 {
        return String::new();
    }
    const L_INDICES: [u32; 14] = [0, 2, 3, 5, 6, 7, 9, 11, 12, 14, 15, 16, 17, 18];
    const V_INDICES: [u32; 6] = [0, 4, 8, 13, 18, 20];
    let zero_based = (value - 1) as usize;
    let l = L_INDICES[zero_based % L_INDICES.len()];
    let v = V_INDICES[(zero_based / L_INDICES.len()) % V_INDICES.len()];
    let code = 0xAC00 + (l * 21 + v) * 28;
    char::from_u32(code).map_or_else(String::new, |ch| ch.to_string())
}

fn format_chosung(value: u32) -> String {
    if value == 0 {
        return String::new();
    }
    const JAMO: [&str; 14] = [
        "ㄱ", "ㄴ", "ㄷ", "ㄹ", "ㅁ", "ㅂ", "ㅅ", "ㅇ", "ㅈ", "ㅊ", "ㅋ", "ㅌ", "ㅍ", "ㅎ",
    ];
    let zero_based = (value - 1) as usize;
    let glyph = JAMO[zero_based % JAMO.len()];
    let repeat = ((zero_based / JAMO.len()) + 1).min(MAX_MARKER_TEXT_LENGTH);
    glyph.repeat(repeat)
}

fn format_korean_digits(value: u32, table: &[&str; 10]) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() * 3);
    for b in digits.bytes() {
        out.push_str(table[usize::from(b - b'0')]);
    }
    out
}

fn format_korean_under_10000(n: u32) -> String {
    const PLACES: [(u32, &str); 4] = [(1000, "천"), (100, "백"), (10, "십"), (1, "")];
    let mut rem = n;
    let mut out = String::new();
    for (divisor, unit) in PLACES {
        let digit = rem / divisor;
        rem %= divisor;
        if digit == 0 {
            continue;
        }
        if digit > 1 || divisor == 1 {
            out.push_str(SINO_DIGITS[digit as usize]);
        }
        out.push_str(unit);
    }
    out
}

fn format_korean_counting(value: u32) -> String {
    if value == 0 {
        return "영".to_owned();
    }
    const MYRIAD_UNITS: [&str; 3] = ["", "만", "억"];
    let mut rem = value;
    let mut parts: Vec<String> = Vec::new();
    for (idx, unit) in MYRIAD_UNITS.iter().enumerate() {
        if rem == 0 {
            break;
        }
        let chunk = rem % 10_000;
        rem /= 10_000;
        if chunk == 0 {
            continue;
        }
        let mut part = if idx == 1 && chunk == 1 {
            String::new()
        } else {
            format_korean_under_10000(chunk)
        };
        part.push_str(unit);
        parts.push(part);
    }
    parts.into_iter().rev().collect()
}

fn format_korean_legal(value: u32) -> String {
    const NATIVE_ONES: [&str; 10] = [
        "", "하나", "둘", "셋", "넷", "다섯", "여섯", "일곱", "여덟", "아홉",
    ];
    const NATIVE_TENS: [&str; 10] = [
        "", "열", "스물", "서른", "마흔", "쉰", "예순", "일흔", "여든", "아흔",
    ];
    if value == 0 {
        return "영".to_owned();
    }
    if value >= 100 {
        return format_korean_counting(value);
    }
    let tens = (value / 10) as usize;
    let ones = (value % 10) as usize;
    format!("{}{}", NATIVE_TENS[tens], NATIVE_ONES[ones])
}

fn try_format_basic(fmt: NumberFormat, n: u32) -> Option<String> {
    Some(match fmt {
        NumberFormat::Decimal | NumberFormat::DecimalHalfWidth => n.to_string(),
        NumberFormat::DecimalZero => {
            if n < 10 {
                format!("0{n}")
            } else {
                n.to_string()
            }
        }
        NumberFormat::UpperRoman => format_upper_roman(n),
        NumberFormat::LowerRoman => format_upper_roman(n).to_ascii_lowercase(),
        NumberFormat::UpperLetter => format_upper_letter(n),
        NumberFormat::LowerLetter => format_upper_letter(n).to_ascii_lowercase(),
        NumberFormat::Ordinal => format_ordinal(n),
        NumberFormat::CardinalText => capitalize(&cardinal_words(n)),
        NumberFormat::OrdinalText => format_ordinal_text(n),
        NumberFormat::Hex => format!("{n:X}"),
        NumberFormat::Chicago => format_chicago(n),
        NumberFormat::NumberInDash => format!("- {n} -"),
        NumberFormat::Bullet | NumberFormat::None => String::new(),
        _ => return None,
    })
}

fn try_format_east_asian(fmt: NumberFormat, n: u32) -> Option<String> {
    Some(match fmt {
        NumberFormat::Ganada => format_ganada(n),
        NumberFormat::Chosung => format_chosung(n),
        NumberFormat::KoreanDigital => format_korean_digits(n, &HANGUL_DIGITS),
        NumberFormat::KoreanDigital2 | NumberFormat::TaiwaneseDigital => {
            format_korean_digits(n, &HANJA_DIGITS)
        }
        NumberFormat::KoreanCounting => format_korean_counting(n),
        NumberFormat::KoreanLegal => format_korean_legal(n),
        NumberFormat::Aiueo => format_cyclic_repeat(n, &AIUEO_HALF),
        NumberFormat::AiueoFullWidth => format_cyclic_repeat(n, &AIUEO_FULL),
        NumberFormat::Iroha => format_cyclic_repeat(n, &IROHA_HALF),
        NumberFormat::IrohaFullWidth => format_cyclic_repeat(n, &IROHA_FULL),
        NumberFormat::IdeographDigital => format_korean_digits(n, &IDEOGRAPH_DIGITS),
        NumberFormat::JapaneseCounting | NumberFormat::JapaneseDigitalTenThousand => {
            format_cjk_counting(n, &JAPANESE_COUNTING)
        }
        NumberFormat::JapaneseLegal => format_cjk_counting(n, &JAPANESE_LEGAL),
        NumberFormat::ChineseCounting | NumberFormat::ChineseCountingThousand => {
            format_cjk_counting(n, &CHINESE_SIMPLIFIED)
        }
        NumberFormat::ChineseLegalSimplified => format_cjk_counting(n, &CHINESE_LEGAL_SIMPLIFIED),
        NumberFormat::TaiwaneseCounting | NumberFormat::TaiwaneseCountingThousand => {
            format_cjk_counting(n, &TAIWANESE_TRADITIONAL)
        }
        NumberFormat::IdeographLegalTraditional => {
            format_cjk_counting(n, &TAIWANESE_LEGAL_TRADITIONAL)
        }
        NumberFormat::IdeographTraditional => format_cyclic_wrap(n, &IDEOGRAPH_TRADITIONAL),
        NumberFormat::IdeographZodiac => format_cyclic_wrap(n, &IDEOGRAPH_ZODIAC),
        NumberFormat::IdeographZodiacTraditional => format_sexagenary_cycle(n),
        _ => return None,
    })
}

fn try_format_regional_and_text(fmt: NumberFormat, n: u32) -> Option<String> {
    Some(match fmt {
        NumberFormat::Hebrew1 => format_hebrew1(n),
        NumberFormat::Hebrew2 => format_cyclic_repeat(n, &HEBREW_22),
        NumberFormat::ArabicAlpha => format_cyclic_repeat(n, &ARABIC_ALPHA_28),
        NumberFormat::ArabicAbjad => format_cyclic_repeat(n, &ARABIC_ABJAD_28),
        NumberFormat::HindiVowels => format_cyclic_repeat(n, &HINDI_VOWELS),
        NumberFormat::HindiConsonants => format_cyclic_repeat(n, &HINDI_CONSONANTS),
        NumberFormat::HindiNumbers => format_korean_digits(n, &HINDI_DIGITS),
        NumberFormat::HindiCounting => format_hindi_counting(n),
        NumberFormat::ThaiLetters => format_cyclic_repeat(n, &THAI_CONSONANTS),
        NumberFormat::ThaiNumbers => format_korean_digits(n, &THAI_DIGITS),
        NumberFormat::ThaiCounting => format_thai_counting(n),
        NumberFormat::VietnameseCounting => format_vietnamese_counting(n),
        NumberFormat::RussianLower => format_cyclic_repeat(n, &RUSSIAN_LOWER),
        NumberFormat::RussianUpper => format_cyclic_repeat(n, &RUSSIAN_UPPER),
        NumberFormat::Bulgarian => format_cyclic_repeat(n, &BULGARIAN_LOWER),
        NumberFormat::BahtText => format!("{}บาทถ้วน", format_thai_counting(n)),
        NumberFormat::DollarText => format!("{} and 00/100", capitalize(&cardinal_words(n))),
        _ => return None,
    })
}

fn try_format_enclosed_or_custom(
    fmt: NumberFormat,
    n: u32,
    custom_format: Option<&str>,
) -> Option<String> {
    Some(match fmt {
        NumberFormat::DecimalFullWidth | NumberFormat::DecimalFullWidth2 => format_fullwidth(n),
        NumberFormat::DecimalEnclosedCircle => format_enclosed_circle(n, 50),
        NumberFormat::DecimalEnclosedCircleChinese => format_enclosed_circle(n, 20),
        NumberFormat::DecimalEnclosedFullstop => format_enclosed_range(n, 0x2488, 20, |v| {
            format!("{v}.")
        }),
        NumberFormat::DecimalEnclosedParen => format_enclosed_range(n, 0x2474, 20, |v| {
            format!("({v})")
        }),
        NumberFormat::IdeographEnclosedCircle => {
            if (1..=10).contains(&n) {
                ENCLOSED_IDEOGRAPHS[(n - 1) as usize].to_owned()
            } else {
                n.to_string()
            }
        }
        NumberFormat::Custom => match custom_format {
            Some(spec) => format_custom_value(n, spec),
            None => n.to_string(),
        },
        _ => return None,
    })
}

fn format_cyclic_repeat(value: u32, table: &[&str]) -> String {
    if value == 0 || table.is_empty() {
        return String::new();
    }
    let idx = (value - 1) as usize;
    let glyph = table[idx % table.len()];
    let repeat = ((idx / table.len()) + 1).min(MAX_MARKER_TEXT_LENGTH);
    glyph.repeat(repeat)
}

fn format_cyclic_wrap(value: u32, table: &[&str]) -> String {
    if value == 0 || table.is_empty() {
        return String::new();
    }
    table[((value - 1) as usize) % table.len()].to_owned()
}

fn format_sexagenary_cycle(value: u32) -> String {
    if value == 0 {
        return String::new();
    }
    let idx = (value - 1) as usize;
    format!(
        "{}{}",
        IDEOGRAPH_TRADITIONAL[idx % IDEOGRAPH_TRADITIONAL.len()],
        IDEOGRAPH_ZODIAC[idx % IDEOGRAPH_ZODIAC.len()]
    )
}

const IDEOGRAPH_DIGITS: [&str; 10] = ["〇", "一", "二", "三", "四", "五", "六", "七", "八", "九"];
const IDEOGRAPH_TRADITIONAL: [&str; 10] = ["甲", "乙", "丙", "丁", "戊", "己", "庚", "辛", "壬", "癸"];
const IDEOGRAPH_ZODIAC: [&str; 12] = [
    "子", "丑", "寅", "卯", "辰", "巳", "午", "未", "申", "酉", "戌", "亥",
];
const ENCLOSED_IDEOGRAPHS: [&str; 10] = ["㊀", "㊁", "㊂", "㊃", "㊄", "㊅", "㊆", "㊇", "㊈", "㊉"];

const AIUEO_HALF: [&str; 46] = [
    "ｱ", "ｲ", "ｳ", "ｴ", "ｵ", "ｶ", "ｷ", "ｸ", "ｹ", "ｺ", "ｻ", "ｼ", "ｽ", "ｾ", "ｿ", "ﾀ", "ﾁ", "ﾂ",
    "ﾃ", "ﾄ", "ﾅ", "ﾆ", "ﾇ", "ﾈ", "ﾉ", "ﾊ", "ﾋ", "ﾌ", "ﾍ", "ﾎ", "ﾏ", "ﾐ", "ﾑ", "ﾒ", "ﾓ", "ﾔ",
    "ﾕ", "ﾖ", "ﾗ", "ﾘ", "ﾙ", "ﾚ", "ﾛ", "ﾜ", "ｦ", "ﾝ",
];
const AIUEO_FULL: [&str; 46] = [
    "ア", "イ", "ウ", "エ", "オ", "カ", "キ", "ク", "ケ", "コ", "サ", "シ", "ス", "セ", "ソ", "タ", "チ", "ツ",
    "テ", "ト", "ナ", "ニ", "ヌ", "ネ", "ノ", "ハ", "ヒ", "フ", "ヘ", "ホ", "マ", "ミ", "ム", "メ", "モ", "ヤ",
    "ユ", "ヨ", "ラ", "リ", "ル", "レ", "ロ", "ワ", "ヲ", "ン",
];
const IROHA_HALF: [&str; 47] = [
    "ｲ", "ﾛ", "ﾊ", "ﾆ", "ﾎ", "ﾍ", "ﾄ", "ﾁ", "ﾘ", "ﾇ", "ﾙ", "ｦ", "ﾜ", "ｶ", "ﾖ", "ﾀ", "ﾚ", "ｿ",
    "ﾂ", "ﾈ", "ﾅ", "ﾗ", "ﾑ", "ｳ", "ｲ", "ﾉ", "ｵ", "ｸ", "ﾔ", "ﾏ", "ｹ", "ﾌ", "ｺ", "ｴ", "ﾃ", "ｱ",
    "ｻ", "ｷ", "ﾕ", "ﾒ", "ﾐ", "ｼ", "ｴ", "ﾋ", "ﾓ", "ｾ", "ｽ",
];
const IROHA_FULL: [&str; 47] = [
    "イ", "ロ", "ハ", "ニ", "ホ", "ヘ", "ト", "チ", "リ", "ヌ", "ル", "ヲ", "ワ", "カ", "ヨ", "タ", "レ", "ソ",
    "ツ", "ネ", "ナ", "ラ", "ム", "ウ", "ヰ", "ノ", "オ", "ク", "ヤ", "マ", "ケ", "フ", "コ", "エ", "テ", "ア",
    "サ", "キ", "ユ", "メ", "ミ", "シ", "ヱ", "ヒ", "モ", "セ", "ス",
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

fn format_cjk_under_10000(n: u32, p: &CjkProfile, allow_omit_ten: bool) -> String {
    let places = [
        (1000, p.thousand, p.omit_one_on_higher),
        (100, p.hundred, p.omit_one_on_higher),
        (10, p.ten, allow_omit_ten && p.omit_one_on_ten && n < 20),
        (1, "", false),
    ];
    let mut rem = n;
    let mut out = String::new();
    let mut pending_zero = false;
    for (div, unit, omit_one) in places {
        let d = rem / div;
        rem %= div;
        if d == 0 {
            if p.use_interior_zero && !out.is_empty() {
                pending_zero = true;
            }
            continue;
        }
        if pending_zero {
            out.push_str(p.digits[0]);
            pending_zero = false;
        }
        if d > 1 || !omit_one {
            out.push_str(p.digits[d as usize]);
        }
        out.push_str(unit);
    }
    out
}

fn format_cjk_counting(value: u32, p: &CjkProfile) -> String {
    if value == 0 {
        return p.digits[0].to_owned();
    }
    if value < 10_000 {
        return format_cjk_under_10000(value, p, true);
    }
    let yi = value / 100_000_000;
    let wan = (value % 100_000_000) / 10_000;
    let lo = value % 10_000;
    let mut out = String::new();
    if yi > 0 {
        out.push_str(&format_cjk_under_10000(yi, p, true));
        out.push_str(p.yi);
    }
    if wan > 0 {
        if yi > 0 && p.use_interior_zero && wan < 1000 {
            out.push_str(p.digits[0]);
        }
        out.push_str(&format_cjk_under_10000(wan, p, yi == 0));
        out.push_str(p.wan);
    }
    if lo > 0 {
        if p.use_interior_zero && lo < 1000 {
            out.push_str(p.digits[0]);
        }
        out.push_str(&format_cjk_under_10000(lo, p, !p.use_interior_zero));
    }
    out
}

const HEBREW_22: [&str; 22] = [
    "א", "ב", "ג", "ד", "ה", "ו", "ז", "ח", "ט", "י", "כ", "ל", "מ", "נ", "ס", "ע", "פ", "צ",
    "ק", "ר", "ש", "ת",
];

fn format_hebrew1(value: u32) -> String {
    if value == 0 {
        return String::new();
    }
    let mut out = String::new();
    let thousands = value / 1000;
    let rem = value % 1000;
    if thousands > 0 {
        out.push_str(&format_hebrew_under_1000(thousands));
        out.push('\'');
    }
    if rem > 0 {
        out.push_str(&format_hebrew_under_1000(rem));
    }
    out
}

fn format_hebrew_under_1000(value: u32) -> String {
    const ONES: [&str; 10] = ["", "א", "ב", "ג", "ד", "ה", "ו", "ז", "ח", "ט"];
    const TENS: [&str; 10] = ["", "י", "כ", "ל", "מ", "נ", "ס", "ע", "פ", "צ"];
    const HUNDREDS: [&str; 10] = ["", "ק", "ר", "ש", "ת", "תק", "תר", "תש", "תת", "תתק"];
    let mut n = value;
    let mut out = String::new();
    while n >= 1000 {
        out.push('ת');
        n -= 400;
    }
    let h = (n / 100) as usize;
    let rem = n % 100;
    out.push_str(HUNDREDS[h]);
    if rem == 15 {
        out.push_str("טו");
    } else if rem == 16 {
        out.push_str("טז");
    } else {
        out.push_str(TENS[(rem / 10) as usize]);
        out.push_str(ONES[(rem % 10) as usize]);
    }
    out
}

const ARABIC_ALPHA_28: [&str; 28] = [
    "أ", "ب", "ت", "ث", "ج", "ح", "خ", "د", "ذ", "ر", "ز", "س", "ش", "ص", "ض", "ط", "ظ", "ع",
    "غ", "ف", "ق", "ك", "ل", "م", "ن", "ه", "و", "ي",
];
const ARABIC_ABJAD_28: [&str; 28] = [
    "أ", "ب", "ج", "د", "ه", "و", "ز", "ح", "ط", "ي", "ك", "ل", "م", "ن", "س", "ع", "ف", "ص",
    "ق", "ر", "ش", "ت", "ث", "خ", "ذ", "ض", "ظ", "غ",
];

const HINDI_VOWELS: [&str; 13] = [
    "अ", "आ", "इ", "ई", "उ", "ऊ", "ऋ", "ए", "ऐ", "ओ", "औ", "अं", "अः",
];
const HINDI_CONSONANTS: [&str; 33] = [
    "क", "ख", "ग", "घ", "ङ", "च", "छ", "ज", "झ", "ञ", "ट", "ठ", "ड", "ढ", "ण", "त", "थ", "द",
    "ध", "न", "प", "फ", "ब", "भ", "म", "य", "र", "ल", "व", "श", "ष", "स", "ह",
];
const HINDI_DIGITS: [&str; 10] = ["०", "१", "२", "३", "४", "५", "६", "७", "८", "९"];
const HINDI_UNDER_100: [&str; 100] = [
    "शून्य", "एक", "दो", "तीन", "चार", "पाँच", "छह", "सात", "आठ", "नौ",
    "दस", "ग्यारह", "बारह", "तेरह", "चौदह", "पंद्रह", "सोलह", "सत्रह", "अठारह", "उन्नीस",
    "बीस", "इक्कीस", "बाईस", "तेईस", "चौबीस", "पच्चीस", "छब्बीस", "सत्ताईस", "अट्ठाईस", "उनतीस",
    "तीस", "इकतीस", "बत्तीस", "तैंतीस", "चौंतीस", "पैंतीस", "छत्तीस", "सैंतीस", "अड़तीस", "उनतालीस",
    "चालीस", "इकतालीस", "बयालीस", "तैंतालीस", "चवालीस", "पैंतालीस", "छयालीस", "सैंतालीस", "अड़तालीस", "उनचास",
    "पचास", "इक्यावन", "बावन", "तिरेपन", "चौवन", "पचपन", "छप्पन", "सत्तावन", "अट्ठावन", "उनसठ",
    "साठ", "इकसठ", "बासठ", "तिरेसठ", "चौंसठ", "पैंसठ", "छियासठ", "सड़सठ", "अड़सठ", "उनहत्तर",
    "सत्तर", "इकहत्तर", "बहत्तर", "तिहत्तर", "चौहत्तर", "पचहत्तर", "छहत्तर", "सतहत्तर", "अठहत्तर", "उनासी",
    "अस्सी", "इक्यासी", "बयासी", "तिरासी", "चौरासी", "पचासी", "छियासी", "सत्तासी", "अट्ठासी", "नवासी",
    "नब्बे", "इक्यानवे", "बानवे", "तिरानवे", "चौरानवे", "पचानवे", "छियानवे", "सत्तानवे", "अट्ठानवे", "निन्यानवे",
];

fn format_hindi_counting(value: u32) -> String {
    if value < 100 {
        return HINDI_UNDER_100[value as usize].to_owned();
    }
    const UNITS: [(u32, &str); 3] = [(100_000, "लाख"), (1_000, "हज़ार"), (100, "सौ")];
    let mut rem = value;
    let mut parts: Vec<String> = Vec::new();
    for (div, label) in UNITS {
        let q = rem / div;
        rem %= div;
        if q > 0 {
            parts.push(format!("{} {label}", format_hindi_counting(q)));
        }
    }
    if rem > 0 {
        parts.push(HINDI_UNDER_100[rem as usize].to_owned());
    }
    parts.join(" ")
}

const THAI_CONSONANTS: [&str; 44] = [
    "ก", "ข", "ฃ", "ค", "ฅ", "ฆ", "ง", "จ", "ฉ", "ช", "ซ", "ฌ", "ญ", "ฎ", "ฏ", "ฐ", "ฑ", "ฒ",
    "ณ", "ด", "ต", "ถ", "ท", "ธ", "น", "บ", "ป", "ผ", "ฝ", "พ", "ฟ", "ภ", "ม", "ย", "ร", "ล",
    "ว", "ศ", "ษ", "ส", "ห", "ฬ", "อ", "ฮ",
];
const THAI_DIGITS: [&str; 10] = ["๐", "๑", "๒", "๓", "๔", "๕", "๖", "๗", "๘", "๙"];

fn format_thai_counting(value: u32) -> String {
    const DIGITS: [&str; 10] = [
        "", "หนึ่ง", "สอง", "สาม", "สี่", "ห้า", "หก", "เจ็ด", "แปด", "เก้า",
    ];
    const PLACES: [&str; 6] = ["", "สิบ", "ร้อย", "พัน", "หมื่น", "แสน"];
    if value == 0 {
        return "ศูนย์".to_owned();
    }
    let digits: Vec<usize> = value
        .to_string()
        .bytes()
        .map(|b| usize::from(b - b'0'))
        .collect();
    let len = digits.len();
    let mut out = String::new();
    for (i, &d) in digits.iter().enumerate() {
        let pos = len - 1 - i;
        if d == 0 {
            continue;
        }
        if pos == 0 && d == 1 && len > 1 {
            out.push_str("เอ็ด");
        } else if pos == 1 && d == 2 {
            out.push_str("ยี่");
        } else if pos == 1 && d == 1 {
            // Omit "หนึ่ง" before "สิบ".
        } else {
            out.push_str(DIGITS[d]);
        }
        out.push_str(PLACES[pos.min(PLACES.len() - 1)]);
    }
    out
}

fn format_vietnamese_under_1000(n: u32, force_hundreds: bool) -> String {
    const DIGITS: [&str; 10] = [
        "không", "một", "hai", "ba", "bốn", "năm", "sáu", "bảy", "tám", "chín",
    ];
    let h = (n / 100) as usize;
    let t = ((n / 10) % 10) as usize;
    let o = (n % 10) as usize;
    let mut parts: Vec<&str> = Vec::new();
    if h > 0 || force_hundreds {
        parts.push(DIGITS[h]);
        parts.push("trăm");
    }
    if t == 0 && o > 0 && (h > 0 || force_hundreds) {
        parts.push("lẻ");
    } else if t == 1 {
        parts.push("mười");
    } else if t >= 2 {
        parts.push(DIGITS[t]);
        parts.push("mươi");
    }
    if o > 0 {
        let ones_word = match (t, o) {
            (2.., 1) => "mốt",
            (1.., 5) => "lăm",
            _ => DIGITS[o],
        };
        parts.push(ones_word);
    }
    parts.join(" ")
}

fn format_vietnamese_counting(value: u32) -> String {
    if value == 0 {
        return "không".to_owned();
    }
    let hi = value / 1_000;
    let lo = value % 1_000;
    if hi == 0 {
        return format_vietnamese_under_1000(lo, false);
    }
    let mut out = format!("{} nghìn", format_vietnamese_under_1000(hi, false));
    if lo > 0 {
        out.push(' ');
        out.push_str(&format_vietnamese_under_1000(lo, true));
    }
    out
}

const RUSSIAN_LOWER: [&str; 28] = [
    "а", "б", "в", "г", "д", "е", "ж", "з", "и", "к", "л", "м", "н", "о", "п", "р", "с", "т",
    "у", "ф", "х", "ц", "ч", "ш", "щ", "э", "ю", "я",
];
const RUSSIAN_UPPER: [&str; 28] = [
    "А", "Б", "В", "Г", "Д", "Е", "Ж", "З", "И", "К", "Л", "М", "Н", "О", "П", "Р", "С", "Т",
    "У", "Ф", "Х", "Ц", "Ч", "Ш", "Щ", "Э", "Ю", "Я",
];
const BULGARIAN_LOWER: [&str; 30] = [
    "а", "б", "в", "г", "д", "е", "ж", "з", "и", "й", "к", "л", "м", "н", "о", "п", "р", "с",
    "т", "у", "ф", "х", "ц", "ч", "ш", "щ", "ъ", "ь", "ю", "я",
];

fn format_fullwidth(value: u32) -> String {
    value
        .to_string()
        .bytes()
        .filter_map(|b| char::from_u32(0xFF10 + u32::from(b - b'0')))
        .collect()
}

fn format_enclosed_circle(value: u32, max_circled: u32) -> String {
    if value == 0 {
        return "⓪".to_owned();
    }
    if value <= 20 && value <= max_circled {
        return char::from_u32(0x2460 + value - 1)
            .map_or_else(|| value.to_string(), |c| c.to_string());
    }
    if (21..=35).contains(&value) && value <= max_circled {
        return char::from_u32(0x3251 + value - 21)
            .map_or_else(|| value.to_string(), |c| c.to_string());
    }
    if (36..=50).contains(&value) && value <= max_circled {
        return char::from_u32(0x32B1 + value - 36)
            .map_or_else(|| value.to_string(), |c| c.to_string());
    }
    value.to_string()
}

fn format_enclosed_range(
    value: u32,
    base_cp: u32,
    max_val: u32,
    fallback: impl FnOnce(u32) -> String,
) -> String {
    if (1..=max_val).contains(&value) {
        char::from_u32(base_cp + value - 1)
            .map_or_else(|| value.to_string(), |c| c.to_string())
    } else {
        fallback(value)
    }
}

fn format_custom_value(value: u32, spec: &str) -> String {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return value.to_string();
    }
    if let Some(mapped) = format_custom_sample_sequence(value, trimmed) {
        return mapped.chars().take(MAX_MARKER_TEXT_LENGTH).collect();
    }
    if let Some(formatted) = format_custom_numeric_mask(value, trimmed) {
        return formatted.chars().take(MAX_MARKER_TEXT_LENGTH).collect();
    }
    value.to_string()
}

fn format_custom_sample_sequence(value: u32, trimmed: &str) -> Option<String> {
    let direct = match trimmed {
        "1, 2, 3, ..." => Some(NumberFormat::Decimal.format_value(value)),
        "I, II, III, ..." => Some(NumberFormat::UpperRoman.format_value(value)),
        "i, ii, iii, ..." => Some(NumberFormat::LowerRoman.format_value(value)),
        "A, B, C, ..." => Some(NumberFormat::UpperLetter.format_value(value)),
        "a, b, c, ..." => Some(NumberFormat::LowerLetter.format_value(value)),
        "1st, 2nd, 3rd, ..." => Some(NumberFormat::Ordinal.format_value(value)),
        "One, Two, Three, ..." => Some(NumberFormat::CardinalText.format_value(value)),
        "First, Second, Third, ..." => Some(NumberFormat::OrdinalText.format_value(value)),
        _ => None,
    };
    if direct.is_some() {
        return direct;
    }
    if trimmed.contains(',')
        && let Some((first, _)) = trimmed.split_once(',')
    {
        let tok = first.trim();
        if !tok.is_empty() && tok.bytes().all(|b| b.is_ascii_digit()) && tok.starts_with('0') {
            let width = tok.len().min(16);
            return Some(format!("{value:0>width$}"));
        }
    }
    None
}

fn format_custom_numeric_mask(value: u32, spec: &str) -> Option<String> {
    let first_ph = spec.find(['0', '#'])?;
    let last_ph = spec.rfind(['0', '#'])?;
    let prefix = &spec[..first_ph];
    let core = &spec[first_ph..=last_ph];
    let suffix = &spec[last_ph + 1..];

    let use_commas = core.contains(',');
    let (int_pat, frac_pat) = core.split_once('.').unwrap_or((core, ""));
    let min_int_digits = int_pat.chars().filter(|&c| c == '0').count().min(16);
    let decimals = frac_pat
        .chars()
        .filter(|&c| c == '0' || c == '#')
        .count()
        .min(6);

    let mut int_str = if min_int_digits > 0 {
        format!("{value:0>min_int_digits$}")
    } else {
        value.to_string()
    };
    if use_commas {
        int_str = insert_commas_ascii(&int_str);
    }
    let mut out = String::with_capacity(prefix.len() + int_str.len() + decimals + suffix.len() + 1);
    out.push_str(prefix);
    out.push_str(&int_str);
    if decimals > 0 {
        out.push('.');
        for _ in 0..decimals {
            out.push('0');
        }
    }
    out.push_str(suffix);
    Some(out)
}

fn insert_commas_ascii(digits: &str) -> String {
    let mut rev = String::with_capacity(digits.len() + digits.len() / 3);
    for (idx, ch) in digits.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            rev.push(',');
        }
        rev.push(ch);
    }
    rev.chars().rev().collect()
}

#[cfg(test)]
mod tests {
    use rocx_store::WML_NS;

    use super::{NumberFormat, NumberingResolver};
    use crate::cascade::StyleCascade;
    use crate::compat::CompatibilityProfile;
    use crate::tests::build_test_pkg;
    use crate::theme::ThemeCatalog;

    #[test]
    fn number_format_variants_and_boundary_values() {
        assert_eq!(NumberFormat::from_wml("unknown"), NumberFormat::Decimal);
        assert_eq!(NumberFormat::Decimal.format_value(42), "42");
        assert_eq!(NumberFormat::DecimalZero.format_value(4), "04");
        assert_eq!(NumberFormat::DecimalZero.format_value(12), "12");
        assert_eq!(NumberFormat::UpperRoman.format_value(1994), "MCMXCIV");
        assert_eq!(NumberFormat::LowerRoman.format_value(4), "iv");
        assert_eq!(NumberFormat::UpperLetter.format_value(27), "AA");
        assert_eq!(NumberFormat::LowerLetter.format_value(2), "b");
        assert_eq!(NumberFormat::Ordinal.format_value(11), "11th");
        assert_eq!(NumberFormat::Ordinal.format_value(21), "21st");
        assert_eq!(
            NumberFormat::CardinalText.format_value(1005),
            "One thousand five"
        );
        assert_eq!(NumberFormat::OrdinalText.format_value(21), "Twenty-first");
        assert_eq!(NumberFormat::Hex.format_value(255), "FF");
        assert_eq!(NumberFormat::Chicago.format_value(5), "**");
        assert_eq!(NumberFormat::NumberInDash.format_value(3), "- 3 -");
        assert_eq!(NumberFormat::Bullet.format_value(1), "");
        assert_eq!(NumberFormat::None.format_value(1), "");
        assert!(!NumberFormat::Decimal.format_value(u32::MAX).is_empty());
    }

    fn assert_format_cases(fmt: NumberFormat, cases: &[(u32, &str)]) {
        for &(val, expected) in cases {
            assert_eq!(fmt.format_value(val), expected, "{fmt:?}({val})");
        }
        assert!(!fmt.format_value(u32::MAX).is_empty());
    }

    #[test]
    fn korean_number_formats_wml_and_hangul_sequences() {
        for (wml, expected) in [
            ("ganada", NumberFormat::Ganada),
            ("chosung", NumberFormat::Chosung),
            ("koreanDigital", NumberFormat::KoreanDigital),
            ("koreanDigital2", NumberFormat::KoreanDigital2),
            ("koreanCounting", NumberFormat::KoreanCounting),
            ("koreanLegal", NumberFormat::KoreanLegal),
        ] {
            assert_eq!(NumberFormat::from_wml(wml), expected);
        }

        assert_eq!(NumberFormat::Ganada.format_value(0), "");
        assert_format_cases(
            NumberFormat::Ganada,
            &[
                (1, "가"),
                (14, "하"),
                (15, "거"),
                (23, "저"),
                (29, "고"),
                (43, "구"),
                (57, "그"),
                (71, "기"),
                (84, "히"),
                (85, "가"),
            ],
        );

        assert_eq!(NumberFormat::Chosung.format_value(0), "");
        assert_format_cases(
            NumberFormat::Chosung,
            &[(1, "ㄱ"), (14, "ㅎ"), (15, "ㄱㄱ"), (23, "ㅈㅈ"), (29, "ㄱㄱㄱ")],
        );
    }

    #[test]
    fn korean_number_formats_digital_counting_and_legal() {
        assert_format_cases(
            NumberFormat::KoreanDigital,
            &[
                (0, "영"),
                (1, "일"),
                (10, "일영"),
                (14, "일사"),
                (23, "이삼"),
                (99, "구구"),
                (100, "일영영"),
                (10000, "일영영영영"),
            ],
        );
        assert_format_cases(
            NumberFormat::KoreanDigital2,
            &[
                (0, "零"),
                (1, "一"),
                (10, "一零"),
                (14, "一四"),
                (23, "二三"),
                (99, "九九"),
                (100, "一零零"),
                (10000, "一零零零零"),
            ],
        );
        assert_format_cases(
            NumberFormat::KoreanCounting,
            &[
                (0, "영"),
                (1, "일"),
                (10, "십"),
                (14, "십사"),
                (15, "십오"),
                (23, "이십삼"),
                (99, "구십구"),
                (100, "백"),
                (1000, "천"),
                (10000, "만"),
                (10001, "만일"),
                (12345, "만이천삼백사십오"),
                (u32::MAX, "구십구만구천구백구십구"),
            ],
        );
        assert_format_cases(
            NumberFormat::KoreanLegal,
            &[
                (0, "영"),
                (1, "하나"),
                (10, "열"),
                (14, "열넷"),
                (15, "열다섯"),
                (23, "스물셋"),
                (99, "아흔아홉"),
                (100, "백"),
                (10000, "만"),
            ],
        );
        assert_eq!(super::format_korean_counting(100_000_000), "일억");
    }

    #[test]
    fn numbering_resolver_handles_invalid_ids_overrides_style_links_and_snapshots() {
        let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let num_xml = format!(
            r#"<w:numbering xmlns:w="{WML_NS}">
                <w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl></w:abstractNum>
                <w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>
                <w:num w:numId="2"><w:abstractNumId w:val="1"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="10"/></w:lvlOverride></w:num>
            </w:numbering>"#
        );
        let pkg = build_test_pkg(&doc, &styles, &settings, None, Some(&num_xml));
        let compat = CompatibilityProfile::from_package(&pkg);
        let theme = ThemeCatalog::from_package(&pkg);
        let cascade = StyleCascade::from_package(&pkg, &theme, &compat);
        let mut resolver = NumberingResolver::from_package(&pkg, &compat, &cascade);

        assert!(resolver.resolve_level("0", 0).is_none());
        assert!(resolver.resolve_level("1", 9).is_none());
        assert!(resolver.resolve_level("99", 0).is_none());

        assert_eq!(resolver.advance("1", 0).expect("1.").marker_text, "1.");
        let snap = resolver.snapshot();
        assert_eq!(resolver.advance("1", 0).expect("2.").marker_text, "2.");
        assert_eq!(resolver.advance("2", 0).expect("10.").marker_text, "10.");
        resolver.restore(snap);
        assert_eq!(
            resolver.advance("1", 0).expect("2. restored").marker_text,
            "2."
        );
        resolver.reset();
        assert_eq!(
            resolver
                .advance("1", 0)
                .expect("1. after reset")
                .marker_text,
            "1."
        );
    }

    #[test]
    fn japanese_chinese_and_taiwanese_formats_with_boundaries() {
        for (wml, expected) in [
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
        ] {
            assert_eq!(NumberFormat::from_wml(wml), expected);
            assert_eq!(expected.to_wml(), wml);
        }

        assert_eq!(NumberFormat::Aiueo.format_value(0), "");
        assert_format_cases(
            NumberFormat::Aiueo,
            &[(1, "ｱ"), (10, "ｺ"), (46, "ﾝ"), (47, "ｱｱ")],
        );
        assert_format_cases(
            NumberFormat::AiueoFullWidth,
            &[(1, "ア"), (10, "コ"), (46, "ン"), (47, "アア")],
        );
        assert_format_cases(
            NumberFormat::Iroha,
            &[(1, "ｲ"), (9, "ﾘ"), (10, "ﾇ"), (47, "ｽ"), (48, "ｲｲ")],
        );
        assert_format_cases(
            NumberFormat::IrohaFullWidth,
            &[(1, "イ"), (9, "リ"), (10, "ヌ"), (47, "ス"), (48, "イイ")],
        );
        assert_format_cases(
            NumberFormat::IdeographDigital,
            &[(0, "〇"), (1, "一"), (10, "一〇"), (100, "一〇〇"), (1000, "一〇〇〇")],
        );
        assert_format_cases(
            NumberFormat::JapaneseCounting,
            &[
                (0, "〇"),
                (1, "一"),
                (10, "十"),
                (99, "九十九"),
                (100, "百"),
                (1000, "千"),
                (10000, "一万"),
            ],
        );
        assert_format_cases(
            NumberFormat::JapaneseDigitalTenThousand,
            &[(0, "〇"), (1, "一"), (10, "十"), (100, "百"), (1000, "千"), (10000, "一万")],
        );
        assert_format_cases(
            NumberFormat::JapaneseLegal,
            &[(0, "零"), (1, "壱"), (10, "拾"), (99, "九拾九"), (100, "百"), (1000, "仟")],
        );
        assert_format_cases(
            NumberFormat::ChineseCounting,
            &[
                (0, "零"),
                (1, "一"),
                (10, "十"),
                (99, "九十九"),
                (100, "一百"),
                (105, "一百零五"),
                (1000, "一千"),
                (10001, "一万零一"),
            ],
        );
        assert_format_cases(
            NumberFormat::ChineseCountingThousand,
            &[(0, "零"), (1, "一"), (10, "十"), (100, "一百"), (1000, "一千")],
        );
        assert_format_cases(
            NumberFormat::ChineseLegalSimplified,
            &[(0, "零"), (1, "壹"), (10, "壹拾"), (99, "玖拾玖"), (100, "壹佰"), (1000, "壹仟")],
        );
        assert_format_cases(
            NumberFormat::TaiwaneseCounting,
            &[(0, "零"), (1, "一"), (10, "十"), (100, "一百"), (1000, "一千"), (10000, "一萬")],
        );
        assert_format_cases(
            NumberFormat::TaiwaneseCountingThousand,
            &[(0, "零"), (1, "一"), (10, "十"), (100, "一百"), (1000, "一千")],
        );
        assert_format_cases(
            NumberFormat::TaiwaneseDigital,
            &[(0, "零"), (1, "一"), (10, "一零"), (99, "九九"), (100, "一零零"), (1000, "一零零零")],
        );
        assert_format_cases(
            NumberFormat::IdeographLegalTraditional,
            &[(0, "零"), (1, "壹"), (10, "壹拾"), (100, "壹佰"), (1000, "壹仟"), (10000, "壹萬")],
        );
        assert_eq!(NumberFormat::IdeographTraditional.format_value(0), "");
        assert_format_cases(NumberFormat::IdeographTraditional, &[(1, "甲"), (10, "癸"), (11, "甲")]);
        assert_eq!(NumberFormat::IdeographZodiac.format_value(0), "");
        assert_format_cases(NumberFormat::IdeographZodiac, &[(1, "子"), (12, "亥"), (13, "子")]);
        assert_eq!(NumberFormat::IdeographZodiacTraditional.format_value(0), "");
        assert_format_cases(
            NumberFormat::IdeographZodiacTraditional,
            &[(1, "甲子"), (10, "癸酉"), (60, "癸亥"), (61, "甲子")],
        );
    }

    #[test]
    fn regional_script_cyrillic_enclosed_and_custom_formats() {
        for (wml, expected) in [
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
        ] {
            assert_eq!(NumberFormat::from_wml(wml), expected, "from_wml({wml})");
        }

        assert_eq!(NumberFormat::Hebrew1.format_value(0), "");
        assert_format_cases(
            NumberFormat::Hebrew1,
            &[(1, "א"), (10, "י"), (15, "טו"), (16, "טז"), (99, "צט"), (100, "ק"), (1000, "א'")],
        );
        assert_eq!(NumberFormat::Hebrew2.format_value(0), "");
        assert_format_cases(NumberFormat::Hebrew2, &[(1, "א"), (22, "ת"), (23, "אא")]);
        assert_eq!(NumberFormat::ArabicAlpha.format_value(0), "");
        assert_format_cases(NumberFormat::ArabicAlpha, &[(1, "أ"), (28, "ي"), (29, "أأ")]);
        assert_eq!(NumberFormat::ArabicAbjad.format_value(0), "");
        assert_format_cases(NumberFormat::ArabicAbjad, &[(1, "أ"), (10, "ي"), (28, "غ")]);
        assert_eq!(NumberFormat::HindiVowels.format_value(0), "");
        assert_format_cases(NumberFormat::HindiVowels, &[(1, "अ"), (10, "ओ"), (14, "अअ")]);
        assert_eq!(NumberFormat::HindiConsonants.format_value(0), "");
        assert_format_cases(NumberFormat::HindiConsonants, &[(1, "क"), (33, "ह"), (34, "कक")]);
        assert_format_cases(
            NumberFormat::HindiNumbers,
            &[(0, "०"), (1, "१"), (10, "१०"), (99, "९९"), (100, "१००"), (1000, "१०००")],
        );
        assert_format_cases(
            NumberFormat::HindiCounting,
            &[(0, "शून्य"), (1, "एक"), (10, "दस"), (99, "निन्यानवे"), (100, "एक सौ"), (1000, "एक हज़ार")],
        );
        assert_eq!(NumberFormat::ThaiLetters.format_value(0), "");
        assert_format_cases(NumberFormat::ThaiLetters, &[(1, "ก"), (44, "ฮ"), (45, "กก")]);
        assert_format_cases(
            NumberFormat::ThaiNumbers,
            &[(0, "๐"), (1, "๑"), (10, "๑๐"), (99, "๙๙"), (100, "๑๐๐"), (1000, "๑๐๐๐")],
        );
        assert_format_cases(
            NumberFormat::ThaiCounting,
            &[
                (0, "ศูนย์"),
                (1, "หนึ่ง"),
                (10, "สิบ"),
                (11, "สิบเอ็ด"),
                (21, "ยี่สิบเอ็ด"),
                (99, "เก้าสิบเก้า"),
                (100, "หนึ่งร้อย"),
                (1000, "หนึ่งพัน"),
            ],
        );
        assert_format_cases(
            NumberFormat::VietnameseCounting,
            &[
                (0, "không"),
                (1, "một"),
                (10, "mười"),
                (15, "mười lăm"),
                (21, "hai mươi mốt"),
                (99, "chín mươi chín"),
                (100, "một trăm"),
                (1000, "một nghìn"),
            ],
        );
        assert_eq!(NumberFormat::RussianLower.format_value(0), "");
        assert_format_cases(NumberFormat::RussianLower, &[(1, "а"), (10, "к"), (28, "я"), (29, "аа")]);
        assert_eq!(NumberFormat::RussianUpper.format_value(0), "");
        assert_format_cases(NumberFormat::RussianUpper, &[(1, "А"), (10, "К"), (28, "Я"), (29, "АА")]);
        assert_eq!(NumberFormat::Bulgarian.format_value(0), "");
        assert_format_cases(NumberFormat::Bulgarian, &[(1, "а"), (10, "й"), (30, "я"), (31, "аа")]);
        assert_format_cases(
            NumberFormat::BahtText,
            &[(0, "ศูนย์บาทถ้วน"), (1, "หนึ่งบาทถ้วน"), (10, "สิบบาทถ้วน")],
        );
        assert_format_cases(
            NumberFormat::DollarText,
            &[(0, "Zero and 00/100"), (1, "One and 00/100"), (100, "One hundred and 00/100")],
        );
        assert_format_cases(
            NumberFormat::DecimalFullWidth,
            &[(0, "０"), (1, "１"), (10, "１０"), (99, "９９"), (100, "１００"), (1000, "１０００")],
        );
        assert_format_cases(
            NumberFormat::DecimalFullWidth2,
            &[(0, "０"), (1, "１"), (10, "１０"), (100, "１００")],
        );
        assert_format_cases(
            NumberFormat::DecimalHalfWidth,
            &[(0, "0"), (1, "1"), (10, "10"), (1000, "1000")],
        );
        assert_format_cases(
            NumberFormat::DecimalEnclosedCircle,
            &[(0, "⓪"), (1, "①"), (10, "⑩"), (21, "㉑"), (50, "㊿"), (99, "99"), (100, "100")],
        );
        assert_format_cases(
            NumberFormat::DecimalEnclosedCircleChinese,
            &[(0, "⓪"), (1, "①"), (10, "⑩"), (20, "⑳"), (99, "99")],
        );
        assert_format_cases(
            NumberFormat::DecimalEnclosedFullstop,
            &[(0, "0."), (1, "⒈"), (10, "⒑"), (20, "⒛"), (99, "99.")],
        );
        assert_format_cases(
            NumberFormat::DecimalEnclosedParen,
            &[(0, "(0)"), (1, "⑴"), (10, "⑽"), (20, "⒇"), (99, "(99)")],
        );
        assert_format_cases(
            NumberFormat::IdeographEnclosedCircle,
            &[(0, "0"), (1, "㊀"), (10, "㊉"), (99, "99")],
        );

        assert_eq!(
            NumberFormat::Custom.format_value_with_custom(7, Some("000")),
            "007"
        );
        assert_eq!(
            NumberFormat::Custom.format_value_with_custom(1234, Some("#,##0")),
            "1,234"
        );
        assert_eq!(
            NumberFormat::Custom.format_value_with_custom(5, Some("Ch. 00")),
            "Ch. 05"
        );
        assert_eq!(
            NumberFormat::Custom.format_value_with_custom(3, Some("01, 02, 03, ...")),
            "03"
        );
        assert_eq!(
            NumberFormat::Custom.format_value_with_custom(4, Some("I, II, III, ...")),
            "IV"
        );
    }

    #[test]
    fn style_link_multi_level_type_and_legacy_fallbacks() {
        let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="numbering" w:styleId="BaseList"/>
                <w:style w:type="numbering" w:styleId="ChildList"><w:basedOn w:val="BaseList"/></w:style>
            </w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let num_xml = format!(
            r#"<w:numbering xmlns:w="{WML_NS}">
                <w:abstractNum w:abstractNumId="1">
                    <w:multiLevelType w:val="singleLevel"/>
                    <w:styleLink w:val="BaseList"/>
                    <w:lvl w:ilvl="0">
                        <w:start w:val="1"/>
                        <w:numFmt w:val="custom" w:format="000"/>
                        <w:lvlText w:val="%1)"/>
                        <w:legacy w:legacy="1" w:legacySpace="360" w:legacyIndent="180"/>
                    </w:lvl>
                </w:abstractNum>
                <w:abstractNum w:abstractNumId="2">
                    <w:multiLevelType w:val="hybridMultilevel"/>
                    <w:numStyleLink w:val="ChildList"/>
                </w:abstractNum>
                <w:abstractNum w:abstractNumId="3">
                    <w:multiLevelType w:val="multilevel"/>
                    <w:lvl w:ilvl="0">
                        <w:numFmt w:val="decimal"/>
                        <w:lvlText w:val="%1."/>
                        <w:legacy w:legacy="1" w:legacySpace="360" w:legacyIndent="180"/>
                        <w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr>
                    </w:lvl>
                </w:abstractNum>
                <w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>
                <w:num w:numId="2"><w:abstractNumId w:val="2"/></w:num>
                <w:num w:numId="3"><w:abstractNumId w:val="3"/></w:num>
            </w:numbering>"#
        );
        let pkg = build_test_pkg(&doc, &styles, &settings, None, Some(&num_xml));
        let compat = CompatibilityProfile::from_package(&pkg);
        let theme = ThemeCatalog::from_package(&pkg);
        let cascade = StyleCascade::from_package(&pkg, &theme, &compat);
        let mut resolver = NumberingResolver::from_package(&pkg, &compat, &cascade);

        assert_eq!(
            resolver.multi_level_type("1"),
            Some(super::MultiLevelType::SingleLevel)
        );
        assert_eq!(
            resolver.multi_level_type("2"),
            Some(super::MultiLevelType::SingleLevel)
        );
        assert_eq!(
            resolver.multi_level_type("3"),
            Some(super::MultiLevelType::Multilevel)
        );

        // numId=2 resolves via numStyleLink -> ChildList -> basedOn BaseList -> styleLink -> abstractNum 1.
        // singleLevel fallback maps ilvl=2 to ilvl=0 cleanly.
        let item = resolver.advance("2", 2).expect("styleLink + singleLevel");
        assert_eq!(item.abstract_num_id, "1");
        assert_eq!(item.ilvl, 0);
        assert_eq!(item.marker_text, "001)");
        assert_eq!(item.indent.left_pt, 27.0); // (180 + 360) twips = 27pt
        assert_eq!(item.indent.hanging_pt, 18.0); // 360 twips = 18pt
        assert_eq!(item.explicit_numbering_tab_stop_pt, Some(27.0));

        // Explicit <w:pPr><w:ind> on numId=3 takes precedence over legacy indent fallback.
        let item3 = resolver.advance("3", 0).expect("explicit pPr precedence");
        assert_eq!(item3.indent.left_pt, 36.0);
        assert_eq!(item3.indent.hanging_pt, 18.0);
    }

    #[test]
    fn pic_bullet_resolves_vml_and_drawingml_with_numbering_rels_and_falls_back() {
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS,
            CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
            OoxmlPackage, REL_TYPE_IMAGE, REL_TYPE_NUMBERING, REL_TYPE_OFFICE_DOCUMENT,
            REL_TYPE_SETTINGS, REL_TYPE_STYLES, write_zip_deterministic,
        };

        let r_ns = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let v_ns = "urn:schemas-microsoft-com:vml";
        let wp_ns = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
        let a_ns = "http://schemas.openxmlformats.org/drawingml/2006/main";
        let pic_ns = "http://schemas.openxmlformats.org/drawingml/2006/picture";

        let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let num_xml = format!(
            r#"<w:numbering xmlns:w="{WML_NS}" xmlns:r="{r_ns}" xmlns:v="{v_ns}" xmlns:wp="{wp_ns}" xmlns:a="{a_ns}" xmlns:pic="{pic_ns}">
                <w:numPicBullet w:numPicBulletId="0">
                    <w:pict>
                        <v:shape id="pb0" style="width:12pt;height:12pt">
                            <v:imagedata r:id="rIdBulletVml"/>
                        </v:shape>
                    </w:pict>
                </w:numPicBullet>
                <w:numPicBullet w:numPicBulletId="1">
                    <w:drawing>
                        <wp:inline>
                            <wp:extent cx="152400" cy="152400"/>
                            <a:graphic><a:graphicData><pic:pic><pic:blipFill>
                                <a:blip r:embed="rIdBulletDml"/>
                            </pic:blipFill></pic:pic></a:graphicData></a:graphic>
                        </wp:inline>
                    </w:drawing>
                </w:numPicBullet>
                <w:numPicBullet w:numPicBulletId="2">
                    <w:pict><v:shape><v:imagedata r:id="rIdExternal"/></v:shape></w:pict>
                </w:numPicBullet>
                <w:abstractNum w:abstractNumId="0">
                    <w:lvl w:ilvl="0">
                        <w:numFmt w:val="bullet"/>
                        <w:lvlPicBulletId w:val="0"/>
                        <w:lvlText w:val="•"/>
                    </w:lvl>
                    <w:lvl w:ilvl="1">
                        <w:numFmt w:val="bullet"/>
                        <w:lvlPicBulletId w:val="1"/>
                        <w:lvlText w:val="◦"/>
                    </w:lvl>
                    <w:lvl w:ilvl="2">
                        <w:numFmt w:val="bullet"/>
                        <w:lvlPicBulletId w:val="2"/>
                        <w:lvlText w:val="▪"/>
                    </w:lvl>
                </w:abstractNum>
                <w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>
            </w:numbering>"#
        );
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdNum" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/></Relationships>"#
        );
        let num_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdBulletVml" Type="{REL_TYPE_IMAGE}" Target="media/b0.png"/><Relationship Id="rIdBulletDml" Type="{REL_TYPE_IMAGE}" Target="media/b1.png"/><Relationship Id="rIdExternal" Type="{REL_TYPE_IMAGE}" Target="https://example.com/b.png" TargetMode="External"/></Relationships>"#
        );
        let dummy_png = b"\x89PNG\r\n\x1a\n";
        let entries = [
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".to_owned(), doc_rels.as_bytes()),
            ("word/_rels/numbering.xml.rels".to_owned(), num_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
            ("word/numbering.xml".to_owned(), num_xml.as_bytes()),
            ("word/media/b0.png".to_owned(), dummy_png.as_slice()),
            ("word/media/b1.png".to_owned(), dummy_png.as_slice()),
        ];
        let zip = write_zip_deterministic(&entries).expect("zip");
        let pkg = OoxmlPackage::from_bytes(&zip, &rocx_contracts::ResourceLimits::DEFAULT)
            .expect("open pkg")
            .0;

        let compat = CompatibilityProfile::from_package(&pkg);
        let theme = ThemeCatalog::from_package(&pkg);
        let cascade = StyleCascade::from_package(&pkg, &theme, &compat);
        let mut resolver = NumberingResolver::from_package(&pkg, &compat, &cascade);

        let vml_item = resolver.advance("1", 0).expect("vml bullet");
        let pb0 = vml_item.pic_bullet.expect("vml pic_bullet");
        assert_eq!(pb0.numbering_part_id.as_str(), "word/numbering.xml");
        assert_eq!(pb0.rel_id.as_ref(), "rIdBulletVml");
        assert_eq!(pb0.width_pt, Some(12.0));
        assert_eq!(pb0.height_pt, Some(12.0));
        assert_eq!(vml_item.marker_text, "");

        let dml_item = resolver.advance("1", 1).expect("dml bullet");
        let pb1 = dml_item.pic_bullet.expect("dml pic_bullet");
        assert_eq!(pb1.rel_id.as_ref(), "rIdBulletDml");
        assert!((pb1.width_pt.expect("w") - 12.0).abs() < 0.01);
        assert!((pb1.height_pt.expect("h") - 12.0).abs() < 0.01);
        assert_eq!(dml_item.marker_text, "");

        // External target in numbering.xml.rels must fall back cleanly to lvlText.
        let ext_item = resolver.advance("1", 2).expect("external fallback");
        assert!(ext_item.pic_bullet.is_none());
        assert_eq!(ext_item.marker_text, "▪");
    }
}
