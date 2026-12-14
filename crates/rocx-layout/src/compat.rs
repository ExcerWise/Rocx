//! Named MS Word compatibility modes and compatibility profile rules.
//!
//! All numeric `compatibilityMode` comparisons live exclusively in this module.
//! Downstream layout and cascade modules query [`CompatibilityProfile::applies`] with a
//! typed [`CompatibilityRule`].

use std::collections::BTreeSet;

use rocx_contracts::ParagraphComposerMode;
use rocx_store::{
    OoxmlElement, OoxmlNode, OoxmlPackage, ROCX_EXT_NS, XmlNamespace, settings_part_id,
};
use serde::{Deserialize, Serialize};

const WORD_COMPAT_URI: &str = "http://schemas.microsoft.com/office/word";

const FLAG_ADJUST_LINE_HEIGHT_IN_TABLE: u64 = 1 << 0;
const FLAG_DO_NOT_BREAK_WRAPPED_TABLES: u64 = 1 << 1;
const FLAG_DO_NOT_EXPAND_SHIFT_RETURN: u64 = 1 << 2;
const FLAG_DO_NOT_USE_HTML_PARAGRAPH_AUTO_SPACING: u64 = 1 << 3;
const FLAG_DO_NOT_USE_INDENT_AS_NUMBERING_TAB_STOP: u64 = 1 << 4;
const FLAG_NO_COLUMN_BALANCE: u64 = 1 << 5;
const FLAG_NO_EXTRA_LINE_SPACING: u64 = 1 << 6;
const FLAG_SPLIT_PG_BREAK_AND_PARA_MARK: u64 = 1 << 7;
const FLAG_BALANCE_SINGLE_BYTE_DOUBLE_BYTE_WIDTH: u64 = 1 << 8;
const FLAG_USE_WORD97_LINE_BREAK_RULES: u64 = 1 << 9;
const FLAG_UL_TRAIL_SPACE: u64 = 1 << 10;
const FLAG_NO_TAB_HANG_IND: u64 = 1 << 11;
const FLAG_SPACE_FOR_UL: u64 = 1 << 12;
const FLAG_SUPPRESS_BOTTOM_SPACING: u64 = 1 << 13;
const FLAG_SUPPRESS_TOP_SPACING: u64 = 1 << 14;
const FLAG_SUPPRESS_TOP_SPACING_WP: u64 = 1 << 15;
const FLAG_SUPPRESS_SP_BF_AFTER_PG_BRK: u64 = 1 << 16;
const FLAG_SWAP_BORDERS_FACING_PAGES: u64 = 1 << 17;
const FLAG_DO_NOT_AUTOFIT_CONSTRAINED_TABLES: u64 = 1 << 18;
const FLAG_ALLOW_SPACE_OF_SAME_STYLE_IN_TABLE: u64 = 1 << 19;
const FLAG_DO_NOT_WRAP_TEXT_WITH_PUNCT: u64 = 1 << 20;
const FLAG_USE_ASIAN_BREAK_RULES: u64 = 1 << 21;
const FLAG_AUTOFIT_TO_FIRST_FIXED_WIDTH_CELL: u64 = 1 << 22;
const FLAG_DISPLAY_HANGUL_FIXED_WIDTH: u64 = 1 << 23;
const FLAG_FORGET_LAST_TAB_ALIGNMENT: u64 = 1 << 24;
const FLAG_NO_LEADING: u64 = 1 << 25;
const FLAG_TRUNCATE_FONT_HEIGHTS_LIKE_WP6: u64 = 1 << 26;
const FLAG_WRAP_TRAIL_SPACES: u64 = 1 << 27;
const FLAG_SHAPE_LAYOUT_LIKE_WW8: u64 = 1 << 28;
const FLAG_LAYOUT_RAW_TABLE_WIDTH: u64 = 1 << 29;
const FLAG_LAYOUT_TABLE_ROWS_APART: u64 = 1 << 30;
const FLAG_USE_SINGLE_BORDER_FOR_CONTIGUOUS_CELLS: u64 = 1 << 31;
const FLAG_DO_NOT_LEAVE_BACKSLASH_ALONE: u64 = 1 << 32;
const FLAG_FOOTNOTE_LAYOUT_LIKE_WW8_ON: u64 = 1 << 33;
const FLAG_FOOTNOTE_LAYOUT_LIKE_WW8_OFF: u64 = 1 << 34;

/// Broad Word layout generation derived from `w:compatSetting[@w:name="compatibilityMode"]`.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum CompatibilityModeClass {
    /// Absent, refused, 11 (Word 2003), 12 (Word 2007 default), or 14 (Word 2010).
    #[default]
    Legacy = 0,
    /// 15 (Word 2013+) and any value above 15.
    Modern = 1,
    /// Any other explicit numeric mode (such as 13, reported as unreadable by Word).
    Unlisted = 2,
}

/// Resolution state for a `w:compatSetting` option.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum SettingState {
    /// Option was not declared.
    #[default]
    Unset = 0,
    /// Option was explicitly enabled (`1`, `true`, `on`).
    Enabled = 1,
    /// Option was explicitly disabled.
    Disabled = 2,
    /// Multiple declarations conflicted or violated single-declaration semantics.
    Ambiguous = 3,
}

/// Named Word layout compatibility rules.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum CompatibilityRule {
    OptionalLigatures,
    FixedParagraphSpacing,
    IgnoreIndentAsNumberingTabStop,
    PageBreakMarkOnNextPage,
    PreserveExactLineBaseline,
    StrictTableStyleHierarchy,
    UnstretchedManualBreakLines,
    AdjustLineHeightInTable,
    DoNotBreakWrappedTables,
    ContextualSpacingCollapse,
    BalanceSingleByteDoubleByteWidth,
    UnderlineTrailingSpaces,
    NoColumnBalance,
    UseWord97LineBreakRules,
    HeaderFooterAnchorsWrapText,
    JustifiedSpaceShrink,
    LargestWrapTieLeft,
    PageBreakLinesStretch,
    WrappedAnchorsEndAtBottomMargin,
    WrappedAnchorsStayBelowTopMargin,
    NoTabHangInd,
    SpaceForUnderline,
    SuppressBottomSpacing,
    SuppressTopSpacing,
    SuppressTopSpacingWP,
    SuppressSpaceBeforeAfterPageBreak,
    SwapBordersFacingPages,
    DoNotAutofitConstrainedTables,
    AllowSpaceOfSameStyleInTable,
    /// Retained and wired for East Asian hanging-punctuation suppression (Phase 2 EA layout).
    DoNotWrapTextWithPunct,
    /// Retained and wired for East Asian kinsoku line-breaking enforcement (Phase 2 EA layout).
    UseAsianBreakRules,
    AutofitToFirstFixedWidthCell,
    DisplayHangulFixedWidth,
    ForgetLastTabAlignment,
    NoLeading,
    TruncateFontHeightsLikeWP6,
    WrapTrailSpaces,
    ShapeLayoutLikeWW8,
    LayoutRawTableWidth,
    LayoutTableRowsApart,
    UseSingleBorderForContiguousCells,
    DoNotLeaveBackslashAlone,
    FootnoteLayoutLikeWW8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReadingMode {
    OnOrMissing,
    NotOff,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RepeatPolicy {
    Last,
    First,
}

/// Compact document compatibility profile parsed once from `word/settings.xml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct CompatibilityProfile {
    mode_value: Option<u16>,
    mode_class: CompatibilityModeClass,
    mode_refused: bool,
    open_type_features: SettingState,
    override_table_style_hierarchy: SettingState,
    legacy_flags: u64,
    paragraph_composer: ParagraphComposerMode,
}

impl CompatibilityProfile {
    /// Reads the compatibility profile from `pkg`'s `word/settings.xml` part (if present).
    #[must_use]
    pub fn from_package(pkg: &OoxmlPackage) -> Self {
        let root = settings_part_id(pkg)
            .and_then(|id| pkg.part(&id))
            .map(|part| part.root.as_ref());
        Self::from_settings_root(root)
    }

    /// Parses a `w:settings` root element (or `None` for defaults).
    #[must_use]
    pub fn from_settings_root(root: Option<&OoxmlElement>) -> Self {
        let Some(root) = root else {
            return Self::default();
        };

        let is_settings = root.is_wml("settings");
        let mut parser = CompatParserState::default();

        for child in &root.children {
            let Some(compat) = child.as_element() else {
                continue;
            };
            if !compat.is_wml("compat") {
                continue;
            }
            parser.visit_compat_element(compat, is_settings);
        }

        if parser.mode_declarations > 1 {
            parser.mode_value = None;
        }
        let mut mode_refused = parser.mode_declarations > 0 && parser.mode_value.is_none();

        if is_settings
            && parser.mode_value.is_none()
            && parser.mode_declarations <= 1
            && let Some(rescued) = rescue_direct_settings_mode(root)
        {
            parser.mode_value = Some(rescued);
            mode_refused = false;
        }

        Self {
            mode_value: parser.mode_value,
            mode_class: classify_mode_value(parser.mode_value),
            mode_refused,
            open_type_features: parser.open_type_features,
            override_table_style_hierarchy: parser.override_table_style_hierarchy,
            legacy_flags: parser.legacy_flags,
            paragraph_composer: parser.paragraph_composer,
        }
    }

    /// Declared compatibility mode integer (`11..=9999`), or `None` when absent or refused.
    #[must_use]
    pub const fn mode_value(&self) -> Option<u16> {
        self.mode_value
    }

    /// Classified compatibility generation (`Legacy`, `Modern`, or `Unlisted`).
    #[must_use]
    pub const fn mode_class(&self) -> CompatibilityModeClass {
        self.mode_class
    }

    /// True when `compatibilityMode` was declared in `w:compat` but malformed or duplicated.
    #[must_use]
    pub const fn mode_refused(&self) -> bool {
        self.mode_refused
    }

    /// Resolution state of `enableOpenTypeFeatures`.
    #[must_use]
    pub const fn open_type_features_state(&self) -> SettingState {
        self.open_type_features
    }

    /// Resolution state of `overrideTableStyleFontSizeAndJustification`.
    #[must_use]
    pub const fn override_table_style_state(&self) -> SettingState {
        self.override_table_style_hierarchy
    }

    /// Document paragraph line-breaking composer (`Greedy` default).
    #[must_use]
    pub const fn paragraph_composer(&self) -> ParagraphComposerMode {
        self.paragraph_composer
    }

    /// Packed deterministic bit digest of all resolved compatibility rules and flags.
    #[must_use]
    pub(crate) const fn stable_bits(&self) -> u64 {
        (self.legacy_flags & ((1u64 << 48) - 1))
            | ((self.mode_class as u64) << 48)
            | ((self.mode_refused as u64) << 51)
            | ((self.open_type_features as u64) << 52)
            | ((self.override_table_style_hierarchy as u64) << 55)
            | ((self.paragraph_composer as u64) << 58)
    }

    /// Evaluates whether a named MS Word compatibility rule applies under this profile.
    #[must_use]
    pub const fn applies(&self, rule: CompatibilityRule) -> bool {
        match rule {
            CompatibilityRule::OptionalLigatures => match self.open_type_features {
                SettingState::Enabled => true,
                SettingState::Disabled | SettingState::Ambiguous => false,
                SettingState::Unset => matches!(self.mode_class, CompatibilityModeClass::Modern),
            },
            CompatibilityRule::FixedParagraphSpacing => {
                self.has_flag(FLAG_DO_NOT_USE_HTML_PARAGRAPH_AUTO_SPACING)
            }
            CompatibilityRule::IgnoreIndentAsNumberingTabStop => {
                self.has_flag(FLAG_DO_NOT_USE_INDENT_AS_NUMBERING_TAB_STOP)
            }
            CompatibilityRule::PageBreakMarkOnNextPage => {
                self.has_flag(FLAG_SPLIT_PG_BREAK_AND_PARA_MARK)
                    && matches!(self.mode_class, CompatibilityModeClass::Legacy)
            }
            CompatibilityRule::PreserveExactLineBaseline => {
                self.has_flag(FLAG_NO_EXTRA_LINE_SPACING)
            }
            CompatibilityRule::StrictTableStyleHierarchy => {
                matches!(self.override_table_style_hierarchy, SettingState::Enabled)
            }
            CompatibilityRule::UnstretchedManualBreakLines => {
                self.has_flag(FLAG_DO_NOT_EXPAND_SHIFT_RETURN)
            }
            CompatibilityRule::AdjustLineHeightInTable => {
                self.has_flag(FLAG_ADJUST_LINE_HEIGHT_IN_TABLE)
            }
            CompatibilityRule::DoNotBreakWrappedTables => {
                self.has_flag(FLAG_DO_NOT_BREAK_WRAPPED_TABLES)
            }
            CompatibilityRule::NoColumnBalance => {
                self.has_flag(FLAG_NO_COLUMN_BALANCE)
                    && matches!(self.mode_class, CompatibilityModeClass::Legacy)
            }
            CompatibilityRule::ContextualSpacingCollapse => {
                !matches!(self.mode_class, CompatibilityModeClass::Unlisted)
            }
            CompatibilityRule::BalanceSingleByteDoubleByteWidth => {
                self.has_flag(FLAG_BALANCE_SINGLE_BYTE_DOUBLE_BYTE_WIDTH)
            }
            CompatibilityRule::UnderlineTrailingSpaces => self.has_flag(FLAG_UL_TRAIL_SPACE),
            CompatibilityRule::NoTabHangInd => self.has_flag(FLAG_NO_TAB_HANG_IND),
            CompatibilityRule::UseWord97LineBreakRules => {
                self.has_flag(FLAG_USE_WORD97_LINE_BREAK_RULES)
            }
            CompatibilityRule::SpaceForUnderline => self.has_flag(FLAG_SPACE_FOR_UL),
            CompatibilityRule::SuppressBottomSpacing => {
                self.has_flag(FLAG_SUPPRESS_BOTTOM_SPACING)
            }
            CompatibilityRule::SuppressTopSpacing => self.has_flag(FLAG_SUPPRESS_TOP_SPACING),
            CompatibilityRule::SuppressTopSpacingWP => {
                self.has_flag(FLAG_SUPPRESS_TOP_SPACING_WP)
            }
            CompatibilityRule::SuppressSpaceBeforeAfterPageBreak => {
                self.has_flag(FLAG_SUPPRESS_SP_BF_AFTER_PG_BRK)
            }
            CompatibilityRule::SwapBordersFacingPages => {
                self.has_flag(FLAG_SWAP_BORDERS_FACING_PAGES)
            }
            CompatibilityRule::DoNotAutofitConstrainedTables => {
                self.has_flag(FLAG_DO_NOT_AUTOFIT_CONSTRAINED_TABLES)
            }
            CompatibilityRule::AllowSpaceOfSameStyleInTable => {
                self.has_flag(FLAG_ALLOW_SPACE_OF_SAME_STYLE_IN_TABLE)
            }
            CompatibilityRule::DoNotWrapTextWithPunct => {
                self.has_flag(FLAG_DO_NOT_WRAP_TEXT_WITH_PUNCT)
            }
            CompatibilityRule::UseAsianBreakRules => self.has_flag(FLAG_USE_ASIAN_BREAK_RULES),
            CompatibilityRule::AutofitToFirstFixedWidthCell => {
                self.has_flag(FLAG_AUTOFIT_TO_FIRST_FIXED_WIDTH_CELL)
            }
            CompatibilityRule::DisplayHangulFixedWidth => {
                self.has_flag(FLAG_DISPLAY_HANGUL_FIXED_WIDTH)
            }
            CompatibilityRule::ForgetLastTabAlignment => {
                self.has_flag(FLAG_FORGET_LAST_TAB_ALIGNMENT)
            }
            CompatibilityRule::NoLeading => self.has_flag(FLAG_NO_LEADING),
            CompatibilityRule::TruncateFontHeightsLikeWP6 => {
                self.has_flag(FLAG_TRUNCATE_FONT_HEIGHTS_LIKE_WP6)
            }
            CompatibilityRule::WrapTrailSpaces => self.has_flag(FLAG_WRAP_TRAIL_SPACES),
            CompatibilityRule::ShapeLayoutLikeWW8 => self.has_flag(FLAG_SHAPE_LAYOUT_LIKE_WW8),
            CompatibilityRule::LayoutRawTableWidth => self.has_flag(FLAG_LAYOUT_RAW_TABLE_WIDTH),
            CompatibilityRule::LayoutTableRowsApart => {
                self.has_flag(FLAG_LAYOUT_TABLE_ROWS_APART)
            }
            CompatibilityRule::UseSingleBorderForContiguousCells => {
                self.has_flag(FLAG_USE_SINGLE_BORDER_FOR_CONTIGUOUS_CELLS)
            }
            CompatibilityRule::DoNotLeaveBackslashAlone => {
                self.has_flag(FLAG_DO_NOT_LEAVE_BACKSLASH_ALONE)
            }
            CompatibilityRule::FootnoteLayoutLikeWW8 => {
                if self.has_flag(FLAG_FOOTNOTE_LAYOUT_LIKE_WW8_ON) {
                    true
                } else if self.has_flag(FLAG_FOOTNOTE_LAYOUT_LIKE_WW8_OFF) {
                    false
                } else {
                    !matches!(self.mode_class, CompatibilityModeClass::Modern)
                }
            }
            CompatibilityRule::PageBreakLinesStretch => {
                matches!(self.mode_class, CompatibilityModeClass::Legacy)
            }
            CompatibilityRule::HeaderFooterAnchorsWrapText
            | CompatibilityRule::JustifiedSpaceShrink
            | CompatibilityRule::LargestWrapTieLeft
            | CompatibilityRule::WrappedAnchorsEndAtBottomMargin
            | CompatibilityRule::WrappedAnchorsStayBelowTopMargin => {
                let ww8_shape_rule = matches!(
                    rule,
                    CompatibilityRule::HeaderFooterAnchorsWrapText
                        | CompatibilityRule::LargestWrapTieLeft
                        | CompatibilityRule::WrappedAnchorsEndAtBottomMargin
                        | CompatibilityRule::WrappedAnchorsStayBelowTopMargin
                );
                matches!(self.mode_class, CompatibilityModeClass::Modern)
                    && !(ww8_shape_rule && self.has_flag(FLAG_SHAPE_LAYOUT_LIKE_WW8))
            }
        }
    }

    const fn has_flag(&self, bit: u64) -> bool {
        (self.legacy_flags & bit) != 0
    }
}

const fn classify_mode_value(value: Option<u16>) -> CompatibilityModeClass {
    match value {
        None | Some(11 | 12 | 14) => CompatibilityModeClass::Legacy,
        Some(v) if v >= 15 => CompatibilityModeClass::Modern,
        Some(_) => CompatibilityModeClass::Unlisted,
    }
}

struct CompatParserState {
    mode_declarations: usize,
    mode_value: Option<u16>,
    open_type_features: SettingState,
    override_table_style_hierarchy: SettingState,
    legacy_flags: u64,
    paragraph_composer: ParagraphComposerMode,
    first_compat: bool,
}

impl Default for CompatParserState {
    fn default() -> Self {
        Self {
            mode_declarations: 0,
            mode_value: None,
            open_type_features: SettingState::Unset,
            override_table_style_hierarchy: SettingState::Unset,
            legacy_flags: 0,
            paragraph_composer: ParagraphComposerMode::Greedy,
            first_compat: true,
        }
    }
}

impl CompatParserState {
    fn visit_compat_element(&mut self, compat: &OoxmlElement, is_settings: bool) {
        let mut seen_in_compat = BTreeSet::new();
        for child in &compat.children {
            let Some(option) = child.as_element() else {
                continue;
            };
            if option.namespace != XmlNamespace::Wml {
                continue;
            }
            if option.local_name.as_ref() == "compatSetting" {
                self.read_compat_setting(option, is_settings);
                continue;
            }
            if !is_settings {
                continue;
            }
            self.read_legacy_option(option, &mut seen_in_compat);
        }
        self.first_compat = false;
    }

    fn read_compat_setting(&mut self, option: &OoxmlElement, is_settings: bool) {
        let Some(name) = option.wml_attr("name") else {
            return;
        };
        let uri = option.wml_attr("uri");
        if uri == Some(ROCX_EXT_NS) {
            if is_settings && name == "rocxParagraphComposer" {
                self.paragraph_composer = match option.wml_attr("val") {
                    Some("multiLine") => ParagraphComposerMode::MultiLine,
                    _ => ParagraphComposerMode::Greedy,
                };
            }
            return;
        }
        if uri != Some(WORD_COMPAT_URI) {
            return;
        }
        let raw = option.wml_attr("val");
        match name {
            "compatibilityMode" => {
                if !is_settings {
                    return;
                }
                self.mode_declarations += 1;
                self.mode_value = raw.and_then(parse_compat_mode_number);
            }
            "enableOpenTypeFeatures" => {
                if !is_settings {
                    return;
                }
                let next = if explicit_on(raw) {
                    SettingState::Enabled
                } else {
                    SettingState::Disabled
                };
                self.open_type_features = match self.open_type_features {
                    SettingState::Unset => next,
                    _ => SettingState::Ambiguous,
                };
            }
            "overrideTableStyleFontSizeAndJustification" => {
                self.override_table_style_hierarchy = if explicit_on(raw) {
                    SettingState::Enabled
                } else {
                    SettingState::Disabled
                };
            }
            _ => {}
        }
    }

    fn read_legacy_option(&mut self, option: &OoxmlElement, seen_in_compat: &mut BTreeSet<String>) {
        let name = option.local_name.as_ref();
        if name == "footnoteLayoutLikeWW8" {
            let enabled = read_on_off(option.wml_attr("val"), ReadingMode::OnOrMissing);
            if enabled {
                self.legacy_flags |= FLAG_FOOTNOTE_LAYOUT_LIKE_WW8_ON;
                self.legacy_flags &= !FLAG_FOOTNOTE_LAYOUT_LIKE_WW8_OFF;
            } else {
                self.legacy_flags |= FLAG_FOOTNOTE_LAYOUT_LIKE_WW8_OFF;
                self.legacy_flags &= !FLAG_FOOTNOTE_LAYOUT_LIKE_WW8_ON;
            }
            return;
        }
        let Some((bit, reading, repeat, invert)) = legacy_option_spec(name) else {
            return;
        };
        if repeat == RepeatPolicy::First
            && (!self.first_compat || !seen_in_compat.insert(name.to_owned()))
        {
            return;
        }
        let enabled = read_on_off(option.wml_attr("val"), reading);
        let set_bit = if invert { !enabled } else { enabled };
        if set_bit {
            self.legacy_flags |= bit;
        } else {
            self.legacy_flags &= !bit;
        }
    }
}

fn legacy_option_spec(name: &str) -> Option<(u64, ReadingMode, RepeatPolicy, bool)> {
    let spec = match name {
        "adjustLineHeightInTable" => (
            FLAG_ADJUST_LINE_HEIGHT_IN_TABLE,
            ReadingMode::NotOff,
            RepeatPolicy::Last,
            false,
        ),
        "doNotBreakWrappedTables" => (
            FLAG_DO_NOT_BREAK_WRAPPED_TABLES,
            ReadingMode::OnOrMissing,
            RepeatPolicy::First,
            false,
        ),
        "doNotExpandShiftReturn" => (
            FLAG_DO_NOT_EXPAND_SHIFT_RETURN,
            ReadingMode::OnOrMissing,
            RepeatPolicy::Last,
            false,
        ),
        "expandShiftReturn" => (
            FLAG_DO_NOT_EXPAND_SHIFT_RETURN,
            ReadingMode::OnOrMissing,
            RepeatPolicy::Last,
            true,
        ),
        "doNotUseHTMLParagraphAutoSpacing" => (
            FLAG_DO_NOT_USE_HTML_PARAGRAPH_AUTO_SPACING,
            ReadingMode::OnOrMissing,
            RepeatPolicy::First,
            false,
        ),
        "doNotUseIndentAsNumberingTabStop" => (
            FLAG_DO_NOT_USE_INDENT_AS_NUMBERING_TAB_STOP,
            ReadingMode::OnOrMissing,
            RepeatPolicy::First,
            false,
        ),
        "noColumnBalance" => (
            FLAG_NO_COLUMN_BALANCE,
            ReadingMode::OnOrMissing,
            RepeatPolicy::Last,
            false,
        ),
        "noExtraLineSpacing" => (
            FLAG_NO_EXTRA_LINE_SPACING,
            ReadingMode::OnOrMissing,
            RepeatPolicy::Last,
            false,
        ),
        "splitPgBreakAndParaMark" => (
            FLAG_SPLIT_PG_BREAK_AND_PARA_MARK,
            ReadingMode::OnOrMissing,
            RepeatPolicy::Last,
            false,
        ),
        "balanceSingleByteDoubleByteWidth" => (
            FLAG_BALANCE_SINGLE_BYTE_DOUBLE_BYTE_WIDTH,
            ReadingMode::OnOrMissing,
            RepeatPolicy::Last,
            false,
        ),
        "useWord97LineBreakRules" => (
            FLAG_USE_WORD97_LINE_BREAK_RULES,
            ReadingMode::OnOrMissing,
            RepeatPolicy::Last,
            false,
        ),
        "ulTrailSpace" => (
            FLAG_UL_TRAIL_SPACE,
            ReadingMode::OnOrMissing,
            RepeatPolicy::Last,
            false,
        ),
        "noTabHangInd" => (
            FLAG_NO_TAB_HANG_IND,
            ReadingMode::OnOrMissing,
            RepeatPolicy::Last,
            false,
        ),
        "spaceForUL" => (
            FLAG_SPACE_FOR_UL,
            ReadingMode::OnOrMissing,
            RepeatPolicy::Last,
            false,
        ),
        "suppressBottomSpacing" => (
            FLAG_SUPPRESS_BOTTOM_SPACING,
            ReadingMode::OnOrMissing,
            RepeatPolicy::Last,
            false,
        ),
        "suppressTopSpacing" => (
            FLAG_SUPPRESS_TOP_SPACING,
            ReadingMode::OnOrMissing,
            RepeatPolicy::Last,
            false,
        ),
        "suppressTopSpacingWP" => (
            FLAG_SUPPRESS_TOP_SPACING_WP,
            ReadingMode::OnOrMissing,
            RepeatPolicy::Last,
            false,
        ),
        "suppressSpBfAfterPgBrk" => (
            FLAG_SUPPRESS_SP_BF_AFTER_PG_BRK,
            ReadingMode::OnOrMissing,
            RepeatPolicy::Last,
            false,
        ),
        "swapBordersFacingPages" => (
            FLAG_SWAP_BORDERS_FACING_PAGES,
            ReadingMode::OnOrMissing,
            RepeatPolicy::Last,
            false,
        ),
        "doNotAutofitConstrainedTables" => (
            FLAG_DO_NOT_AUTOFIT_CONSTRAINED_TABLES,
            ReadingMode::OnOrMissing,
            RepeatPolicy::Last,
            false,
        ),
        "allowSpaceOfSameStyleInTable" => (
            FLAG_ALLOW_SPACE_OF_SAME_STYLE_IN_TABLE,
            ReadingMode::OnOrMissing,
            RepeatPolicy::Last,
            false,
        ),
        "doNotWrapTextWithPunct" => (
            FLAG_DO_NOT_WRAP_TEXT_WITH_PUNCT,
            ReadingMode::OnOrMissing,
            RepeatPolicy::Last,
            false,
        ),
        "useAsianBreakRules" => (
            FLAG_USE_ASIAN_BREAK_RULES,
            ReadingMode::OnOrMissing,
            RepeatPolicy::Last,
            false,
        ),
        "autofitToFirstFixedWidthCell" => (
            FLAG_AUTOFIT_TO_FIRST_FIXED_WIDTH_CELL,
            ReadingMode::OnOrMissing,
            RepeatPolicy::Last,
            false,
        ),
        "displayHangulFixedWidth" => (
            FLAG_DISPLAY_HANGUL_FIXED_WIDTH,
            ReadingMode::OnOrMissing,
            RepeatPolicy::Last,
            false,
        ),
        "forgetLastTabAlignment" => (
            FLAG_FORGET_LAST_TAB_ALIGNMENT,
            ReadingMode::OnOrMissing,
            RepeatPolicy::Last,
            false,
        ),
        "noLeading" => (
            FLAG_NO_LEADING,
            ReadingMode::OnOrMissing,
            RepeatPolicy::Last,
            false,
        ),
        "truncateFontHeightsLikeWP6" => (
            FLAG_TRUNCATE_FONT_HEIGHTS_LIKE_WP6,
            ReadingMode::OnOrMissing,
            RepeatPolicy::Last,
            false,
        ),
        "wrapTrailSpaces" => (
            FLAG_WRAP_TRAIL_SPACES,
            ReadingMode::OnOrMissing,
            RepeatPolicy::Last,
            false,
        ),
        "shapeLayoutLikeWW8" => (
            FLAG_SHAPE_LAYOUT_LIKE_WW8,
            ReadingMode::OnOrMissing,
            RepeatPolicy::Last,
            false,
        ),
        "layoutRawTableWidth" => (
            FLAG_LAYOUT_RAW_TABLE_WIDTH,
            ReadingMode::OnOrMissing,
            RepeatPolicy::Last,
            false,
        ),
        "layoutTableRowsApart" => (
            FLAG_LAYOUT_TABLE_ROWS_APART,
            ReadingMode::OnOrMissing,
            RepeatPolicy::Last,
            false,
        ),
        "useSingleBorderforContiguousCells" => (
            FLAG_USE_SINGLE_BORDER_FOR_CONTIGUOUS_CELLS,
            ReadingMode::OnOrMissing,
            RepeatPolicy::Last,
            false,
        ),
        "doNotLeaveBackslashAlone" => (
            FLAG_DO_NOT_LEAVE_BACKSLASH_ALONE,
            ReadingMode::OnOrMissing,
            RepeatPolicy::Last,
            false,
        ),
        _ => return None,
    };
    Some(spec)
}

fn rescue_direct_settings_mode(root: &OoxmlElement) -> Option<u16> {
    let mut found: Option<u16> = None;
    let mut count = 0usize;
    for node in &root.children {
        let OoxmlNode::Element(elem) = node else {
            continue;
        };
        if !elem.is_wml("compatSetting")
            || elem.wml_attr("name") != Some("compatibilityMode")
            || elem.wml_attr("uri") != Some(WORD_COMPAT_URI)
        {
            continue;
        }
        if let Some(val) = elem.wml_attr("val").and_then(parse_compat_mode_number) {
            found = Some(val);
            count += 1;
        }
    }
    if count == 1 { found } else { None }
}

fn parse_compat_mode_number(raw: &str) -> Option<u16> {
    if raw.is_empty() || raw.len() > 4 || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let val = raw.parse::<u16>().ok()?;
    (val >= 11).then_some(val)
}

fn explicit_on(raw: Option<&str>) -> bool {
    matches!(raw, Some("1" | "true" | "on"))
}

fn read_on_off(raw: Option<&str>, mode: ReadingMode) -> bool {
    match mode {
        ReadingMode::NotOff => !matches!(raw, Some("0" | "false" | "off")),
        ReadingMode::OnOrMissing => match raw {
            None => true,
            Some(v) => matches!(v, "1" | "true" | "on"),
        },
    }
}

#[cfg(test)]
mod tests {
    use rocx_contracts::ParagraphComposerMode;
    use rocx_store::{ROCX_EXT_NS, WML_NS};

    use super::{CompatibilityModeClass, CompatibilityProfile, CompatibilityRule, SettingState};
    use crate::tests::build_test_pkg;

    #[test]
    fn compat_profile_handles_all_modes_conflicting_settings_and_rules() {
        assert_eq!(
            CompatibilityProfile::from_settings_root(None).mode_class(),
            CompatibilityModeClass::Legacy
        );

        let word_uri = "http://schemas.microsoft.com/office/word";
        let min_doc =
            format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
        let min_styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);

        let unlisted_settings = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="{word_uri}" w:val="13"/></w:compat></w:settings>"#
        );
        let unlisted = CompatibilityProfile::from_package(&build_test_pkg(
            &min_doc,
            &min_styles,
            &unlisted_settings,
            None,
            None,
        ));
        assert_eq!(unlisted.mode_class(), CompatibilityModeClass::Unlisted);
        assert_eq!(unlisted.mode_value(), Some(13));

        let dup_settings = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:compat>
                <w:compatSetting w:name="compatibilityMode" w:uri="{word_uri}" w:val="12"/>
                <w:compatSetting w:name="compatibilityMode" w:uri="{word_uri}" w:val="15"/>
                <w:compatSetting w:name="enableOpenTypeFeatures" w:uri="{word_uri}" w:val="1"/>
                <w:compatSetting w:name="enableOpenTypeFeatures" w:uri="{word_uri}" w:val="0"/>
                <w:adjustLineHeightInTable/>
                <w:doNotBreakWrappedTables/>
                <w:doNotExpandShiftReturn/>
                <w:doNotUseIndentAsNumberingTabStop/>
                <w:noColumnBalance/>
                <w:noExtraLineSpacing/>
                <w:balanceSingleByteDoubleByteWidth/>
                <w:useWord97LineBreakRules/>
                <w:ulTrailSpace/>
                <w:noTabHangInd/>
            </w:compat></w:settings>"#
        );
        let dup = CompatibilityProfile::from_package(&build_test_pkg(
            &min_doc,
            &min_styles,
            &dup_settings,
            None,
            None,
        ));
        assert!(dup.mode_refused());
        assert_eq!(dup.open_type_features_state(), SettingState::Ambiguous);
        assert_eq!(dup.override_table_style_state(), SettingState::Unset);
        assert!(dup.applies(CompatibilityRule::AdjustLineHeightInTable));
        assert!(dup.applies(CompatibilityRule::DoNotBreakWrappedTables));
        assert!(dup.applies(CompatibilityRule::UnstretchedManualBreakLines));
        assert!(dup.applies(CompatibilityRule::IgnoreIndentAsNumberingTabStop));
        assert!(dup.applies(CompatibilityRule::NoColumnBalance));
        assert!(dup.applies(CompatibilityRule::PreserveExactLineBaseline));
        assert!(dup.applies(CompatibilityRule::BalanceSingleByteDoubleByteWidth));
        assert!(dup.applies(CompatibilityRule::UseWord97LineBreakRules));
        assert!(dup.applies(CompatibilityRule::UnderlineTrailingSpaces));
        assert!(dup.applies(CompatibilityRule::NoTabHangInd));
        assert!(!dup.applies(CompatibilityRule::OptionalLigatures));
        assert_eq!(dup.paragraph_composer(), ParagraphComposerMode::Greedy);

        let composer_settings = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:compatSetting w:name="rocxParagraphComposer" w:uri="{ROCX_EXT_NS}" w:val="multiLine"/></w:compat></w:settings>"#
        );
        let composer_prof = CompatibilityProfile::from_package(&build_test_pkg(
            &min_doc,
            &min_styles,
            &composer_settings,
            None,
            None,
        ));
        assert_eq!(
            composer_prof.paragraph_composer(),
            ParagraphComposerMode::MultiLine
        );
        let default_prof = CompatibilityProfile::from_settings_root(None);
        assert!(!default_prof.applies(CompatibilityRule::NoTabHangInd));
        assert_ne!(composer_prof.stable_bits(), default_prof.stable_bits());
    }

    #[test]
    fn compat_profile_parses_all_modes_and_expanded_legacy_flags() {
        let word_uri = "http://schemas.microsoft.com/office/word";
        let min_doc =
            format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
        let min_styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);

        for (mode, expected_class) in [
            (11, CompatibilityModeClass::Legacy),
            (12, CompatibilityModeClass::Legacy),
            (14, CompatibilityModeClass::Legacy),
            (15, CompatibilityModeClass::Modern),
            (16, CompatibilityModeClass::Modern),
        ] {
            let settings = format!(
                r#"<w:settings xmlns:w="{WML_NS}"><w:compat>
                    <w:compatSetting w:name="compatibilityMode" w:uri="{word_uri}" w:val="{mode}"/>
                </w:compat></w:settings>"#
            );
            let prof = CompatibilityProfile::from_package(&build_test_pkg(
                &min_doc,
                &min_styles,
                &settings,
                None,
                None,
            ));
            assert_eq!(prof.mode_value(), Some(mode));
            assert_eq!(prof.mode_class(), expected_class);
            assert!(!prof.mode_refused());
            let is_legacy = expected_class == CompatibilityModeClass::Legacy;
            assert_eq!(prof.applies(CompatibilityRule::PageBreakLinesStretch), is_legacy);
            assert_eq!(prof.applies(CompatibilityRule::OptionalLigatures), !is_legacy);
            assert_eq!(prof.applies(CompatibilityRule::JustifiedSpaceShrink), !is_legacy);
            assert_eq!(
                prof.applies(CompatibilityRule::WrappedAnchorsStayBelowTopMargin),
                !is_legacy
            );
        }

        let all_flags_settings = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:compat>
                <w:compatSetting w:name="compatibilityMode" w:uri="{word_uri}" w:val="15"/>
                <w:spaceForUL/>
                <w:suppressBottomSpacing/>
                <w:suppressTopSpacing/>
                <w:suppressTopSpacingWP/>
                <w:suppressSpBfAfterPgBrk/>
                <w:swapBordersFacingPages/>
                <w:doNotAutofitConstrainedTables/>
                <w:allowSpaceOfSameStyleInTable/>
                <w:doNotWrapTextWithPunct/>
                <w:useAsianBreakRules/>
                <w:autofitToFirstFixedWidthCell/>
                <w:displayHangulFixedWidth/>
                <w:forgetLastTabAlignment/>
                <w:noLeading/>
                <w:truncateFontHeightsLikeWP6/>
                <w:wrapTrailSpaces/>
                <w:shapeLayoutLikeWW8/>
                <w:layoutRawTableWidth/>
                <w:layoutTableRowsApart/>
                <w:useSingleBorderforContiguousCells/>
                <w:doNotLeaveBackslashAlone/>
                <w:doNotExpandShiftReturn/>
                <w:expandShiftReturn/>
            </w:compat></w:settings>"#
        );
        let prof = CompatibilityProfile::from_package(&build_test_pkg(
            &min_doc,
            &min_styles,
            &all_flags_settings,
            None,
            None,
        ));
        let expected_enabled = [
            CompatibilityRule::SpaceForUnderline,
            CompatibilityRule::SuppressBottomSpacing,
            CompatibilityRule::SuppressTopSpacing,
            CompatibilityRule::SuppressTopSpacingWP,
            CompatibilityRule::SuppressSpaceBeforeAfterPageBreak,
            CompatibilityRule::SwapBordersFacingPages,
            CompatibilityRule::DoNotAutofitConstrainedTables,
            CompatibilityRule::AllowSpaceOfSameStyleInTable,
            CompatibilityRule::DoNotWrapTextWithPunct,
            CompatibilityRule::UseAsianBreakRules,
            CompatibilityRule::AutofitToFirstFixedWidthCell,
            CompatibilityRule::DisplayHangulFixedWidth,
            CompatibilityRule::ForgetLastTabAlignment,
            CompatibilityRule::NoLeading,
            CompatibilityRule::TruncateFontHeightsLikeWP6,
            CompatibilityRule::WrapTrailSpaces,
            CompatibilityRule::ShapeLayoutLikeWW8,
            CompatibilityRule::LayoutRawTableWidth,
            CompatibilityRule::LayoutTableRowsApart,
            CompatibilityRule::UseSingleBorderForContiguousCells,
            CompatibilityRule::DoNotLeaveBackslashAlone,
        ];
        for rule in expected_enabled {
            assert!(prof.applies(rule), "expected {rule:?} to apply");
        }
        // expandShiftReturn overrides earlier doNotExpandShiftReturn.
        assert!(!prof.applies(CompatibilityRule::UnstretchedManualBreakLines));
        // shapeLayoutLikeWW8 disables Modern anchor rules even under compatibilityMode=15.
        assert!(!prof.applies(CompatibilityRule::WrappedAnchorsStayBelowTopMargin));
        assert!(!prof.applies(CompatibilityRule::WrappedAnchorsEndAtBottomMargin));
        assert!(!prof.applies(CompatibilityRule::HeaderFooterAnchorsWrapText));
        assert!(!prof.applies(CompatibilityRule::LargestWrapTieLeft));
        assert_ne!(
            prof.stable_bits(),
            CompatibilityProfile::from_settings_root(None).stable_bits()
        );

        let off_settings = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:compat>
                <w:spaceForUL w:val="0"/>
                <w:wrapTrailSpaces w:val="false"/>
                <w:expandShiftReturn w:val="off"/>
            </w:compat></w:settings>"#
        );
        let off_prof = CompatibilityProfile::from_package(&build_test_pkg(
            &min_doc,
            &min_styles,
            &off_settings,
            None,
            None,
        ));
        assert!(!off_prof.applies(CompatibilityRule::SpaceForUnderline));
        assert!(!off_prof.applies(CompatibilityRule::WrapTrailSpaces));
        assert!(off_prof.applies(CompatibilityRule::UnstretchedManualBreakLines));
    }
}
