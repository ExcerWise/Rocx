//! OOXML `word/numbering.xml` parser, multilevel counter state machine,
//! numeral/bullet formatters, `lvlOverride`/`lvlRestart` handling, and
//! `IgnoreIndentAsNumberingTabStop` behavior.

use std::collections::{BTreeMap, BTreeSet};

use rocx_contracts::{PartId, Twips};
use rocx_fonts::{detect_symbol_encoding, remap_symbol_char};
use rocx_store::{OoxmlElement, OoxmlPackage, OoxmlProperty, REL_TYPE_NUMBERING, TargetMode};
use serde::{Deserialize, Serialize};

use crate::cascade::{
    ResolvedRunStyle, ResolvedTabStop, StyleCascade, TabStopAlignment, clamp_pt, clamp_signed_pt,
    extract_simple_wml_props, find_wml_child, on_off_str, parse_tabs_element, parse_twips_measure,
};
use crate::compat::{CompatibilityProfile, CompatibilityRule};
use crate::limits::{
    MAX_LEVEL_INDENT_PT, MAX_LIST_VALUE, MAX_LVL_OVERRIDES, MAX_LVL_TEXT_LENGTH,
    MAX_MARKER_TEXT_LENGTH, MAX_NUM_STYLE_LINK_HOPS, MAX_NUMBERING_DEFINITIONS, MAX_STYLE_ID_LEN,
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
}

impl NumberFormat {
    /// Parses a `w:numFmt/@w:val` string into a [`NumberFormat`].
    #[must_use]
    pub fn from_wml(raw: &str) -> Self {
        match raw {
            "decimal" => Self::Decimal,
            "decimalZero" => Self::DecimalZero,
            "upperRoman" => Self::UpperRoman,
            "lowerRoman" => Self::LowerRoman,
            "upperLetter" => Self::UpperLetter,
            "lowerLetter" => Self::LowerLetter,
            "ordinal" => Self::Ordinal,
            "cardinalText" => Self::CardinalText,
            "ordinalText" => Self::OrdinalText,
            "hex" => Self::Hex,
            "chicago" => Self::Chicago,
            "numberInDash" => Self::NumberInDash,
            "bullet" => Self::Bullet,
            "none" => Self::None,
            "ganada" => Self::Ganada,
            "chosung" => Self::Chosung,
            "koreanDigital" => Self::KoreanDigital,
            "koreanDigital2" => Self::KoreanDigital2,
            "koreanCounting" => Self::KoreanCounting,
            "koreanLegal" => Self::KoreanLegal,
            _ => Self::Decimal,
        }
    }

    /// Formats a list counter according to this numbering format.
    #[must_use]
    pub fn format_value(self, value: u32) -> String {
        let n = value.min(MAX_LIST_VALUE);
        match self {
            Self::Decimal => n.to_string(),
            Self::DecimalZero => {
                if n < 10 {
                    format!("0{n}")
                } else {
                    n.to_string()
                }
            }
            Self::UpperRoman => format_upper_roman(n),
            Self::LowerRoman => format_upper_roman(n).to_ascii_lowercase(),
            Self::UpperLetter => format_upper_letter(n),
            Self::LowerLetter => format_upper_letter(n).to_ascii_lowercase(),
            Self::Ordinal => format_ordinal(n),
            Self::CardinalText => capitalize(&cardinal_words(n)),
            Self::OrdinalText => format_ordinal_text(n),
            Self::Hex => format!("{n:X}"),
            Self::Chicago => format_chicago(n),
            Self::NumberInDash => format!("- {n} -"),
            Self::Bullet | Self::None => String::new(),
            Self::Ganada => format_ganada(n),
            Self::Chosung => format_chosung(n),
            Self::KoreanDigital => format_korean_digits(n, &HANGUL_DIGITS),
            Self::KoreanDigital2 => format_korean_digits(n, &HANJA_DIGITS),
            Self::KoreanCounting => format_korean_counting(n),
            Self::KoreanLegal => format_korean_legal(n),
        }
    }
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
    pub lvl_text: String,
    pub lvl_jc: ListMarkerAlign,
    pub suff: NumberingSuffix,
    pub lvl_restart: Option<u32>,
    pub is_lgl: bool,
    pub p_style: Option<String>,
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
            lvl_text: String::new(),
            lvl_jc: ListMarkerAlign::Left,
            suff: NumberingSuffix::Tab,
            lvl_restart: None,
            is_lgl: false,
            p_style: None,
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
    levels: BTreeMap<u8, NumberingLevel>,
    num_style_link: Option<String>,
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
    pub marker_text: String,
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
        let root = find_numbering_part(pkg).map(|p| p.root.as_ref());
        Self::from_root(root, compat, cascade)
    }

    /// Parses a [`NumberingResolver`] from an optional `w:numbering` root element.
    #[must_use]
    pub fn from_root(
        numbering_root: Option<&OoxmlElement>,
        compat: &CompatibilityProfile,
        cascade: &StyleCascade,
    ) -> Self {
        let (abstract_nums, nums) = numbering_root.map(parse_numbering_root).unwrap_or_default();
        Self {
            abstract_nums,
            nums,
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

    /// Resolves `(abstractNumId, NumberingLevel)` for `(num_id, ilvl)`, following
    /// `w:numStyleLink` delegation and `w:lvlOverride` replacements.
    #[must_use]
    pub fn resolve_level(&self, num_id: &str, ilvl: u8) -> Option<(&str, &NumberingLevel)> {
        if ilvl > 8 || num_id.is_empty() || num_id == "0" || num_id.len() > MAX_STYLE_ID_LEN {
            return None;
        }
        let num = self.nums.get(num_id)?;
        let abstract_def = self.follow_style_links(&num.abstract_num_id)?;
        if let Some(ov) = num.overrides.get(&ilvl)
            && let Some(ref replaced) = ov.level
        {
            return Some((&abstract_def.abstract_num_id, replaced));
        }
        let level = abstract_def.levels.get(&ilvl)?;
        Some((&abstract_def.abstract_num_id, level))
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
        let (abstract_id, level) = {
            let (abs_id, lvl) = self.resolve_level(num_id, ilvl)?;
            (abs_id.to_owned(), lvl.clone())
        };

        let starts = self.effective_starts_for_num(num_id);
        let formats = self.effective_formats_for_num(num_id);
        let has_start_override = self
            .nums
            .get(num_id)
            .and_then(|n| n.overrides.get(&ilvl))
            .is_some_and(|ov| ov.start_override.is_some());

        self.ensure_counter_slots(&abstract_id);

        if has_start_override
            && self.restarted_overrides.insert((num_id.to_owned(), ilvl))
            && let Some(init) = self.initialized.get_mut(&abstract_id)
        {
            init[usize::from(ilvl)] = false;
        }

        self.restart_deeper_levels(&abstract_id, num_id, ilvl);
        self.count_skipped_parents(&abstract_id, ilvl, &starts);

        let idx = usize::from(ilvl);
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
        let marker_text = format_marker_text(&level, &expand_counters, &formats, &marker_run_style);
        let uses_indent_tab_stop = level.suff == NumberingSuffix::Tab
            && !self
                .compat
                .applies(CompatibilityRule::IgnoreIndentAsNumberingTabStop);
        let explicit_numbering_tab_stop_pt = compute_explicit_numbering_tab_stop(&level);
        let numbering_tab_stop_pt = compute_numbering_tab_stop(&level, uses_indent_tab_stop);

        Some(ResolvedListItem {
            num_id: num_id.to_owned(),
            abstract_num_id: abstract_id,
            ilvl,
            num_fmt: level.num_fmt,
            marker_text,
            ordinal: (level.num_fmt != NumberFormat::Bullet && level.num_fmt != NumberFormat::None)
                .then_some(counters_snapshot[idx]),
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

    fn follow_style_links<'a>(&'a self, abstract_num_id: &str) -> Option<&'a AbstractNumDef> {
        let mut current = self.abstract_nums.get(abstract_num_id)?;
        let mut visited = BTreeSet::new();
        for _ in 0..MAX_NUM_STYLE_LINK_HOPS {
            let Some(ref style_id) = current.num_style_link else {
                return Some(current);
            };
            if !visited.insert(current.abstract_num_id.clone()) {
                return None;
            }
            let linked_num_id = self.cascade.style_num_id(style_id)?;
            let linked_num = self.nums.get(linked_num_id)?;
            current = self.abstract_nums.get(&linked_num.abstract_num_id)?;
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

fn parse_numbering_root(
    root: &OoxmlElement,
) -> (BTreeMap<String, AbstractNumDef>, BTreeMap<String, NumDef>) {
    let mut abstract_nums = BTreeMap::new();
    let mut nums = BTreeMap::new();
    if !root.is_wml("numbering") {
        return (abstract_nums, nums);
    }

    for node in &root.children {
        let Some(elem) = node.as_element() else {
            continue;
        };
        if elem.is_wml("abstractNum") && abstract_nums.len() < MAX_NUMBERING_DEFINITIONS {
            if let Some(def) = parse_abstract_num(elem) {
                abstract_nums.insert(def.abstract_num_id.clone(), def);
            }
        } else if elem.is_wml("num")
            && nums.len() < MAX_NUMBERING_DEFINITIONS
            && let Some(def) = parse_num_def(elem)
        {
            nums.insert(def.num_id.clone(), def);
        }
    }

    (abstract_nums, nums)
}

fn parse_abstract_num(elem: &OoxmlElement) -> Option<AbstractNumDef> {
    let id = elem.wml_attr("abstractNumId")?.to_owned();
    if id.is_empty() || id.len() > MAX_STYLE_ID_LEN {
        return None;
    }
    let num_style_link = find_wml_child(elem, "numStyleLink")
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
        levels,
        num_style_link,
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

    let num_fmt = find_wml_child(elem, "numFmt")
        .and_then(|e| e.wml_attr("val"))
        .map_or(NumberFormat::Decimal, NumberFormat::from_wml);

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

    let p_pr = find_wml_child(elem, "pPr");
    let indent = parse_level_indent(p_pr);
    let tabs = p_pr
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

    let r_pr = find_wml_child(elem, "rPr")
        .map(|r| extract_simple_wml_props(r, &["rPrChange"]))
        .unwrap_or_default();
    let vanish = r_pr_is_vanish(&r_pr);

    Some((
        NumberingLevel {
            ilvl,
            start,
            num_fmt,
            lvl_text,
            lvl_jc,
            suff,
            lvl_restart,
            is_lgl,
            p_style,
            indent,
            tabs,
            r_pr,
            vanish,
        },
        has_explicit_start,
    ))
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
    expand_lvl_text(&level.lvl_text, counters, &effective_formats)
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

fn expand_lvl_text(lvl_text: &str, counters: &[u32; 9], formats: &[NumberFormat; 9]) -> String {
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
                fmt.format_value(counters[lvl])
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
}
