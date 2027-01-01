use std::collections::BTreeMap;

use regex::Regex;
use rocx_contracts::{
    ComplianceAlignment, ComplianceDomain, CompliancePackInfo, CompliancePackMode,
    ComplianceSeverity,
};
use serde::{Deserialize, Serialize};

pub use crate::compliance::compile::{
    is_valid_pack_id, parse_and_compile_pack, parse_and_validate_pack, parse_length_to_twips,
};

use crate::rules::ProofSpan;

/// Replacement entry for [`ComplianceMatcher::ScriptPunctuation`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptPunctuationReplacement {
    /// ASCII punctuation character to detect.
    pub ascii: char,
    /// Target script-native punctuation string.
    pub replacement: String,
    /// Diagnostic explanation displayed to the user.
    pub message: String,
}

/// Named script categories selectable by [`ComplianceMatcher::ScriptPunctuation`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ComplianceScript {
    /// Arabic block (`U+0600..=U+06FF`).
    Arabic,
    /// Hebrew block (`U+0590..=U+05FF`).
    Hebrew,
    /// Devanagari block (`U+0900..=U+097F`).
    Devanagari,
    /// Hiragana, Katakana, and CJK Unified Ideographs (including Extension A).
    Cjk,
    /// Korean Hangul syllables and Jamo blocks.
    Hangul,
    /// Thai block (`U+0E00..=U+0E7F`).
    Thai,
    /// Cyrillic block (`U+0400..=U+04FF`).
    Cyrillic,
    /// Greek and Coptic block (`U+0370..=U+03FF`).
    Greek,
    /// Any non-ASCII alphabetic character outside the basic Latin blocks.
    AnyNonLatin,
}

/// Relative placement of a unit or symbol in [`ComplianceMatcher::NumberUnitSpace`].
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum NumberUnitPosition {
    /// Unit follows the numeric value (e.g. `10 kg`, `50%`).
    #[default]
    After,
    /// Symbol precedes the numeric value (e.g. `$100`, `€ 100`).
    Before,
}

/// Single glossary entry inside [`ComplianceMatcher::Terminology`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminologyEntry {
    /// Disallowed or variant words/phrases matched by this entry.
    pub patterns: Vec<String>,
    /// Ordered replacement suggestions; empty means warn-only.
    #[serde(default)]
    pub replacements: Vec<String>,
    /// Whether pattern matching is case-sensitive.
    #[serde(default)]
    pub case_sensitive: bool,
    /// Require word boundaries around each pattern.
    #[serde(default = "default_true")]
    pub whole_word: bool,
    /// Optional entry-specific explanation message.
    #[serde(default)]
    pub message: Option<String>,
}

/// Paired delimiter definition inside [`ComplianceMatcher::PairedDelimiter`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DelimiterPair {
    /// Opening delimiter sequence (e.g. `"("`, `"«"`, `"¿"`).
    pub open: String,
    /// Closing delimiter sequence (e.g. `")"`, `"»"`, `"?"`).
    pub close: String,
}

/// Single character replacement entry inside [`ComplianceMatcher::Whitespace`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CharReplacement {
    /// Disallowed character to match.
    pub from: char,
    /// Replacement string.
    pub to: String,
    /// Explanation displayed to the user.
    pub message: String,
}

/// Document story targeted by declarative zones and rule scopes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ComplianceStory {
    /// Main body story.
    Body,
    /// Page header story.
    Header,
    /// Page footer story.
    Footer,
    /// Footnote story.
    Footnote,
    /// Endnote story.
    Endnote,
}

/// Length value expressed as a canonical string (e.g. `"3 cm"`, `"0.5 in"`, `"12 pt"`) or object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum LengthSpec {
    /// Compact string form with unit suffix (`"3 cm"`, `"25 mm"`, `"0.5 in"`, `"12 pt"`).
    Text(String),
    /// Structured numeric value and unit.
    Object {
        /// Numeric magnitude (must be finite and non-negative).
        value: f64,
        /// Unit identifier (`"cm"`, `"mm"`, `"in"`, or `"pt"`).
        unit: String,
    },
}

/// Declarative selector identifying a logical document zone for scoped compliance rules.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ZoneSelector {
    /// Zone spanning paragraphs following a matching heading until the next boundary.
    #[serde(rename_all = "camelCase")]
    SectionByHeading {
        /// Regex matching the opening heading text.
        heading_regex: String,
        /// Optional outline level filter for the opening heading (`1..=9`).
        #[serde(default)]
        heading_outline_levels: Vec<u8>,
        /// Optional style ID filter for the opening heading.
        #[serde(default)]
        heading_style_ids: Vec<String>,
        /// Optional regex matching an explicit closing heading.
        #[serde(default)]
        end_heading_regex: Option<String>,
        /// Optional regex matching a closing body paragraph (e.g. `^Palavras-chave:`).
        #[serde(default)]
        end_paragraph_regex: Option<String>,
        /// Whether the opening heading paragraph itself belongs to the zone.
        #[serde(default)]
        include_heading: bool,
    },
    /// Zone matching individual paragraphs satisfying every specified predicate.
    #[serde(rename_all = "camelCase")]
    ParagraphPredicate {
        /// Allowed document stories.
        #[serde(default)]
        stories: Vec<ComplianceStory>,
        /// Allowed OOXML style IDs (case-insensitive).
        #[serde(default)]
        style_ids: Vec<String>,
        /// Allowed heading outline levels (`1..=9`).
        #[serde(default)]
        outline_levels: Vec<u8>,
        /// Optional regex matched against paragraph text.
        #[serde(default)]
        text_regex: Option<String>,
        /// Optional minimum left indentation.
        #[serde(default)]
        min_indent_left: Option<LengthSpec>,
        /// Optional maximum left indentation.
        #[serde(default)]
        max_indent_left: Option<LengthSpec>,
        /// Optional minimum laid-out line count.
        #[serde(default)]
        min_lines: Option<u32>,
        /// Optional maximum laid-out line count.
        #[serde(default)]
        max_lines: Option<u32>,
        /// Optional minimum word count.
        #[serde(default)]
        min_words: Option<u32>,
        /// Optional maximum word count.
        #[serde(default)]
        max_words: Option<u32>,
        /// Require/forbid leading quotation mark.
        #[serde(default)]
        starts_with_quote: Option<bool>,
        /// Require/forbid table cell context.
        #[serde(default)]
        in_table: Option<bool>,
        /// Require/forbid table header-row context.
        #[serde(default)]
        in_table_header_row: Option<bool>,
    },
}

/// Scope filter constraining which paragraphs or zones a rule applies to.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComplianceRuleScope {
    /// Only evaluate inside these named zones or built-in pseudo-zones.
    #[serde(default)]
    pub zones: Vec<String>,
    /// Skip evaluation inside these named zones or built-in pseudo-zones.
    #[serde(default)]
    pub exclude_zones: Vec<String>,
    /// Only evaluate in these document stories.
    #[serde(default)]
    pub stories: Vec<ComplianceStory>,
    /// Only evaluate for these OOXML style IDs (case-insensitive).
    #[serde(default)]
    pub style_ids: Vec<String>,
    /// Only evaluate for these outline levels (`1..=9`).
    #[serde(default)]
    pub outline_levels: Vec<u8>,
    /// Only evaluate paragraphs with at least this many laid-out lines.
    #[serde(default)]
    pub min_lines: Option<u32>,
    /// Only evaluate paragraphs with at most this many laid-out lines.
    #[serde(default)]
    pub max_lines: Option<u32>,
    /// Only evaluate paragraphs with at least this many words.
    #[serde(default)]
    pub min_words: Option<u32>,
}

/// Canonical required font style preset for [`ComplianceMatcher::ZoneTypography`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ZoneFontStyle {
    /// Neither bold nor italic.
    Regular,
    /// Bold only.
    Bold,
    /// Italic only.
    Italic,
    /// Bold and italic.
    BoldItalic,
}

/// Numeric constraint supporting exact, minimum, maximum, and tolerance bounds.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NumericRangeSpec {
    /// Exact target value (also used as canonical auto-fix target).
    #[serde(default)]
    pub exact: Option<f32>,
    /// Minimum permitted value (inclusive, adjusted by `tolerance`).
    #[serde(default)]
    pub min: Option<f32>,
    /// Maximum permitted value (inclusive, adjusted by `tolerance`).
    #[serde(default)]
    pub max: Option<f32>,
    /// Comparison tolerance (defaults to matcher-specific epsilon).
    #[serde(default)]
    pub tolerance: Option<f32>,
}

/// Geometric length constraint supporting exact, min, max, and tolerance via [`LengthSpec`].
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LengthRangeSpec {
    /// Exact target length (also used as canonical auto-fix target).
    #[serde(default)]
    pub exact: Option<LengthSpec>,
    /// Minimum permitted length.
    #[serde(default)]
    pub min: Option<LengthSpec>,
    /// Maximum permitted length.
    #[serde(default)]
    pub max: Option<LengthSpec>,
    /// Optional comparison tolerance.
    #[serde(default)]
    pub tolerance: Option<LengthSpec>,
}

/// Line-spacing constraint for [`ComplianceMatcher::ParagraphFormat`].
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LineSpacingConstraint {
    /// Multiple of single line spacing (e.g. `1.0`, `1.5`, `2.0`).
    #[serde(default)]
    pub multiple: Option<f32>,
    /// Exact line height.
    #[serde(default)]
    pub exact: Option<LengthSpec>,
    /// Minimum line height.
    #[serde(default)]
    pub at_least: Option<LengthSpec>,
    /// Comparison tolerance (defaults to `0.05` for multiples, `1.0 pt` for fixed lengths).
    #[serde(default)]
    pub tolerance: Option<f32>,
}

/// Elements that can be forbidden inside a zone via [`ComplianceMatcher::ZoneMetrics`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ZoneForbiddenElement {
    /// Citations or bibliographic fields.
    Citation,
    /// Tables.
    Table,
    /// Inline or anchored images/drawings.
    Image,
    /// Mathematical equations.
    Equation,
    /// Numbered or bulleted list items.
    List,
}

/// Expected paper size for [`ComplianceMatcher::PageSetup`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PaperSpec {
    /// Named standard paper size (`"A4"` or `"Letter"`).
    Named(String),
    /// Explicit custom paper dimensions.
    Custom {
        /// Paper width.
        width: LengthSpec,
        /// Paper height.
        height: LengthSpec,
        /// Comparison tolerance (defaults to `3 pt`).
        #[serde(default)]
        tolerance: Option<LengthSpec>,
    },
}

/// Margin constraints for [`ComplianceMatcher::PageSetup`].
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarginsSpec {
    /// Top margin.
    #[serde(default)]
    pub top: Option<LengthSpec>,
    /// Bottom margin.
    #[serde(default)]
    pub bottom: Option<LengthSpec>,
    /// Left (or inside when mirrored) margin.
    #[serde(default)]
    pub left: Option<LengthSpec>,
    /// Right (or outside when mirrored) margin.
    #[serde(default)]
    pub right: Option<LengthSpec>,
    /// Require/forbid `w:mirrorMargins`.
    #[serde(default)]
    pub mirror_margins: Option<bool>,
    /// Comparison tolerance (defaults to `2 pt`).
    #[serde(default)]
    pub tolerance: Option<LengthSpec>,
}

/// Location where `PAGE` fields must appear in a section.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PageNumberLocation {
    /// Page header.
    Header,
    /// Page footer.
    Footer,
}

/// Page numbering format (`decimal` or `lowerRoman`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PageNumberFormat {
    /// Arabic numerals (`1, 2, 3`).
    Decimal,
    /// Lowercase Roman numerals (`i, ii, iii`).
    LowerRoman,
}

/// Pagination constraints for [`ComplianceMatcher::PageSetup`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageNumberingSpec {
    /// Zone name where page numbers must begin appearing.
    #[serde(default)]
    pub required_from_zone: Option<String>,
    /// Zone name before which page numbers should be suppressed.
    #[serde(default)]
    pub suppressed_before_zone: Option<String>,
    /// Required location (`header` or `footer`).
    #[serde(default)]
    pub location: Option<PageNumberLocation>,
    /// Required horizontal alignment of the page-number paragraph.
    #[serde(default)]
    pub alignment: Option<ComplianceAlignment>,
    /// Required numbering format (`decimal` or `lowerRoman`).
    #[serde(default)]
    pub format: Option<PageNumberFormat>,
}

/// Single required/ordered zone entry inside [`ComplianceMatcher::DocumentStructure`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequiredZoneSpec {
    /// Zone name (custom or built-in pseudo-zone).
    pub zone: String,
    /// Whether the zone must appear at least once.
    #[serde(default = "default_true")]
    pub required: bool,
    /// Whether the zone must appear in sequence relative to prior ordered entries.
    #[serde(default)]
    pub ordered: bool,
}

/// Heading numbering rules inside [`ComplianceMatcher::DocumentStructure`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeadingNumberingSpec {
    /// Enforce progressive decimal prefixes (`1`, `1.1`, `1.2`, ...).
    #[serde(default)]
    pub progressive_decimal: bool,
    /// Forbid trailing dot on numeric prefix (e.g. `1.1. Title` -> `1.1 Title`).
    #[serde(default)]
    pub forbid_trailing_dot: bool,
    /// Forbid jumping outline levels (e.g. `H1` directly to `H3`).
    #[serde(default)]
    pub forbid_skipped_levels: bool,
    /// Maximum allowed heading outline depth.
    #[serde(default)]
    pub max_depth: Option<u8>,
    /// Zones exempt from heading numbering checks (e.g. `["abstract", "references"]`).
    #[serde(default)]
    pub unnumbered_zones: Vec<String>,
}

/// Cross-reference check mode for [`ComplianceMatcher::CrossReference`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CrossReferenceMode {
    /// Cross-check body citations against bibliography zone entries.
    CitationToBibliography,
    /// Require acronyms to be expanded on first use.
    AcronymFirstUse,
    /// Require consistent title emphasis (bold/italic/underline) across entries in a zone.
    ConsistentEmphasisInZone,
}

/// Emphasis style tracked by `consistentEmphasisInZone`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EmphasisKind {
    /// Bold emphasis.
    Bold,
    /// Italic emphasis.
    Italic,
    /// Underline emphasis.
    Underline,
}

/// Linear-time declarative rule matcher evaluated over text, runs, paragraphs, or document snapshots.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ComplianceMatcher {
    /// Exact literal phrase or token replacement (or warn-only when no replacements are given).
    #[serde(rename_all = "camelCase")]
    Literal {
        /// Literal substring to match.
        pattern: String,
        /// Optional single replacement suggestion (v1 compatibility).
        #[serde(default)]
        replacement: Option<String>,
        /// Optional ordered list of replacement suggestions (empty = warn-only).
        #[serde(default)]
        replacements: Vec<String>,
        /// Whether matching is case-sensitive.
        #[serde(default)]
        case_sensitive: bool,
        /// Require word boundaries around the match.
        #[serde(default = "default_true")]
        whole_word: bool,
    },
    /// Spacing rules before and after punctuation characters.
    #[serde(rename_all = "camelCase")]
    PunctuationSpacing {
        /// Target punctuation characters.
        punctuation: Vec<char>,
        /// Required horizontal separator before punctuation (e.g. `"\u{202F}"`).
        #[serde(default)]
        require_before: Option<String>,
        /// Forbid whitespace before punctuation when `require_before` is `None`.
        #[serde(default)]
        forbid_before: bool,
        /// Required separator after punctuation (e.g. `" "`).
        #[serde(default)]
        require_after: Option<String>,
        /// Forbid horizontal whitespace immediately after punctuation (e.g. after `(`).
        #[serde(default)]
        forbid_after: bool,
    },
    /// Straight ASCII quotation marks and apostrophes replaced by locale quotes.
    #[serde(rename_all = "camelCase")]
    StraightQuotes {
        /// Opening double quotation mark.
        open_double: String,
        /// Closing double quotation mark.
        close_double: String,
        /// Opening single quotation mark.
        open_single: String,
        /// Closing single quotation mark.
        close_single: String,
        /// Optional apostrophe character (e.g. `"’"`) used inside contractions.
        #[serde(default)]
        apostrophe: Option<String>,
        /// Optional inner spacing inside double quotes (e.g. `"\u{202F}"` in French).
        #[serde(default)]
        inner_space: Option<String>,
    },
    /// Hyphen, dash, ellipsis, and multiplication sign typography rules.
    #[serde(rename_all = "camelCase")]
    DashAndSymbol {
        /// Replacement for `--`.
        #[serde(default)]
        double_hyphen_to: Option<String>,
        /// Replacement for `---`.
        #[serde(default)]
        triple_hyphen_to: Option<String>,
        /// Replacement for ` - ` (spaced hyphen).
        #[serde(default)]
        spaced_hyphen_to: Option<String>,
        /// Replacement for `-` inside numeric ranges like `10-20`.
        #[serde(default)]
        numeric_range_hyphen_to: Option<String>,
        /// Replacement for `...`.
        #[serde(default)]
        triple_dot_to: Option<String>,
        /// Replace ` x ` between digits with ` × `.
        #[serde(default)]
        multiplication_x: bool,
    },
    /// Spacing between numeric values and units/symbols (allows empty separator and prefix symbols).
    #[serde(rename_all = "camelCase")]
    NumberUnitSpace {
        /// Measurement units or symbols (e.g. `"%"`, `"€"`, `"$"`, `"km"`).
        units: Vec<String>,
        /// Desired separator between number and unit (empty string forbids horizontal space).
        separator: String,
        /// Whether units appear after or before the numeric value.
        #[serde(default)]
        position: NumberUnitPosition,
    },
    /// Lowercase conventions, exact required casing, and sentence-initial capitalization.
    #[serde(rename_all = "camelCase")]
    Capitalization {
        /// Exact capitalized tokens that should be lowercase mid-sentence.
        #[serde(default)]
        forbidden_capitalized_words: Vec<String>,
        /// Canonical spellings enforced case-insensitively (e.g. `"GitHub"`, `"macOS"`).
        #[serde(default)]
        required_casing: Vec<String>,
        /// Flag lowercase alphabetic words at sentence start.
        #[serde(default)]
        require_sentence_initial: bool,
    },
    /// Script-specific punctuation checks (W3C `w3.org/TR/typography`).
    #[serde(rename_all = "camelCase")]
    ScriptPunctuation {
        /// Mapping from ASCII punctuation to script-native punctuation.
        replacements: Vec<ScriptPunctuationReplacement>,
        /// Optional script categories activating this check (defaults to the 6 core non-Latin blocks).
        #[serde(default)]
        scripts: Vec<ComplianceScript>,
    },
    /// Multi-entry corporate glossary, preferred terms, banned terms, and brand casing.
    #[serde(rename_all = "camelCase")]
    Terminology {
        /// Glossary pattern-to-replacement entries.
        #[serde(default)]
        entries: Vec<TerminologyEntry>,
        /// Canonical brand/product spellings enforced case-insensitively.
        #[serde(default)]
        exact_casing: Vec<String>,
    },
    /// Bounded linear-time regular expression matcher (pure-Rust `regex` crate, zero backtracking).
    #[serde(rename_all = "camelCase")]
    Pattern {
        /// Regular expression pattern string.
        regex: String,
        /// Optional capture-expansion replacement templates (`$0`, `$1`, `${name}`, `$$`).
        #[serde(default)]
        replacements: Vec<String>,
        /// Case-insensitive matching flag.
        #[serde(default)]
        case_insensitive: bool,
        /// Enable Unicode character classes and case folding.
        #[serde(default = "default_true")]
        unicode: bool,
    },
    /// Balanced delimiter and inner-space hygiene checks within a paragraph.
    #[serde(rename_all = "camelCase")]
    PairedDelimiter {
        /// Opening/closing delimiter pairs to verify.
        pairs: Vec<DelimiterPair>,
        /// Flag unclosed openings or stray closings within the paragraph.
        #[serde(default = "default_true")]
        require_matched: bool,
        /// Flag horizontal whitespace immediately after an opening delimiter.
        #[serde(default)]
        forbid_space_after_open: bool,
        /// Flag horizontal whitespace immediately before a closing delimiter.
        #[serde(default)]
        forbid_space_before_close: bool,
    },
    /// Whitespace and disallowed/replacement character hygiene.
    #[serde(rename_all = "camelCase")]
    Whitespace {
        /// Flag runs of two or more consecutive ASCII spaces.
        #[serde(default)]
        forbid_multiple_spaces: bool,
        /// Flag trailing horizontal whitespace at paragraph end.
        #[serde(default)]
        forbid_trailing_spaces: bool,
        /// Flag literal tab characters in paragraph text.
        #[serde(default)]
        forbid_tabs: bool,
        /// Flag disallowed characters (e.g. zero-width spaces, soft hyphens).
        #[serde(default)]
        forbid_chars: Vec<char>,
        /// Character-to-string replacements (e.g. enforcing straight ASCII quotes).
        #[serde(default)]
        replace_chars: Vec<CharReplacement>,
    },
    /// Plain-language and readability paragraph metrics (always warn-only).
    #[serde(rename_all = "camelCase")]
    ParagraphMetrics {
        /// Maximum UAX #29 words permitted in a single sentence.
        #[serde(default)]
        max_sentence_words: Option<u32>,
        /// Maximum UAX #29 words permitted in a single paragraph.
        #[serde(default)]
        max_paragraph_words: Option<u32>,
        /// Maximum sentences permitted in a single paragraph.
        #[serde(default)]
        max_paragraph_sentences: Option<u32>,
        /// Maximum consecutive ALL-CAPS words (length >= 2) permitted.
        #[serde(default)]
        max_consecutive_all_caps_words: Option<u32>,
        /// Maximum exclamation marks permitted in a single paragraph.
        #[serde(default)]
        max_exclamation_marks: Option<u32>,
    },
    /// Per-zone required font family, style, size, and color enforcer (Scope 3).
    #[serde(rename_all = "camelCase")]
    ZoneTypography {
        /// Shorthand zone filter merged with `rule.scope.zones`.
        #[serde(default)]
        zones: Vec<String>,
        /// Allowed font families (case-insensitive; first entry = auto-fix target).
        #[serde(default)]
        allowed_font_families: Vec<String>,
        /// Explicitly disallowed font families (case-insensitive).
        #[serde(default)]
        forbid_font_families: Vec<String>,
        /// Required font style preset (`regular`, `bold`, `italic`, or `boldItalic`).
        #[serde(default)]
        required_style: Option<ZoneFontStyle>,
        /// Fine-grained bold requirement (overrides `requiredStyle`).
        #[serde(default)]
        require_bold: Option<bool>,
        /// Fine-grained italic requirement (overrides `requiredStyle`).
        #[serde(default)]
        require_italic: Option<bool>,
        /// Fine-grained underline requirement.
        #[serde(default)]
        require_underline: Option<bool>,
        /// Fine-grained all-caps requirement.
        #[serde(default)]
        require_all_caps: Option<bool>,
        /// Fine-grained small-caps requirement.
        #[serde(default)]
        require_small_caps: Option<bool>,
        /// Allow short inline emphasis runs (< 50% of paragraph chars) without failing style.
        #[serde(default)]
        allow_inline_emphasis: bool,
        /// Required font size bounds in points (default tolerance `0.25 pt`).
        #[serde(default)]
        font_size_pt: Option<NumericRangeSpec>,
        /// Allowed `#RRGGBB` text colors (first entry = auto-fix target).
        #[serde(default)]
        allowed_colors_hex: Vec<String>,
    },
    /// Live pattern-anchored inline run formatting check (Scope 2 & Scope 3).
    #[serde(rename_all = "camelCase")]
    RunFormat {
        /// Literal or bounded regex pattern matching target spans.
        pattern: String,
        /// Interpret `pattern` as regex when `true`, literal otherwise.
        #[serde(default = "default_true")]
        is_regex: bool,
        /// Case-insensitive matching flag.
        #[serde(default)]
        case_insensitive: bool,
        /// Optional italic requirement.
        #[serde(default)]
        require_italic: Option<bool>,
        /// Optional bold requirement.
        #[serde(default)]
        require_bold: Option<bool>,
        /// Optional underline requirement.
        #[serde(default)]
        require_underline: Option<bool>,
        /// Optional superscript requirement.
        #[serde(default)]
        require_superscript: Option<bool>,
        /// Optional subscript requirement.
        #[serde(default)]
        require_subscript: Option<bool>,
        /// Optional allowed font families (first = auto-fix target).
        #[serde(default)]
        allowed_font_families: Vec<String>,
        /// Optional font size constraint in points.
        #[serde(default)]
        font_size_pt: Option<NumericRangeSpec>,
    },
    /// Paragraph alignment, line spacing, indents, spacing, and block-quote checks (Scope 3).
    #[serde(rename_all = "camelCase")]
    ParagraphFormat {
        /// Allowed horizontal alignments (first = auto-fix target).
        #[serde(default)]
        allowed_alignments: Vec<ComplianceAlignment>,
        /// Line-spacing constraint.
        #[serde(default)]
        line_spacing: Option<Box<LineSpacingConstraint>>,
        /// Left indentation constraint.
        #[serde(default)]
        indent_left: Option<Box<LengthRangeSpec>>,
        /// Right indentation constraint.
        #[serde(default)]
        indent_right: Option<Box<LengthRangeSpec>>,
        /// First-line indentation constraint.
        #[serde(default)]
        indent_first_line: Option<Box<LengthRangeSpec>>,
        /// Hanging indentation constraint.
        #[serde(default)]
        indent_hanging: Option<Box<LengthRangeSpec>>,
        /// Space-before constraint.
        #[serde(default)]
        space_before: Option<Box<LengthRangeSpec>>,
        /// Space-after constraint.
        #[serde(default)]
        space_after: Option<Box<LengthRangeSpec>>,
        /// Require a blank separator paragraph or sufficient `spaceAfter` between entries.
        #[serde(default)]
        require_blank_line_between_entries: Option<bool>,
        /// Forbid surrounding quotation marks on matching paragraphs (e.g. long block quotes).
        #[serde(default)]
        forbid_outer_quotes: bool,
        /// Require surrounding quotation marks on matching paragraphs (e.g. short quotes).
        #[serde(default)]
        require_outer_quotes: bool,
    },
    /// Aggregate zone paragraph/word count and forbidden-element constraints (Scope 3/4).
    #[serde(rename_all = "camelCase")]
    ZoneMetrics {
        /// Target zone name.
        zone: String,
        /// Minimum non-blank paragraphs in the zone.
        #[serde(default)]
        min_paragraphs: Option<u32>,
        /// Maximum non-blank paragraphs in the zone.
        #[serde(default)]
        max_paragraphs: Option<u32>,
        /// Minimum total words in the zone.
        #[serde(default)]
        min_words: Option<u32>,
        /// Maximum total words in the zone.
        #[serde(default)]
        max_words: Option<u32>,
        /// Forbidden element kinds inside the zone.
        #[serde(default)]
        forbid_elements: Vec<ZoneForbiddenElement>,
        /// Optional zone required to immediately follow this zone.
        #[serde(default)]
        require_followed_by_zone: Option<String>,
    },
    /// Section paper size, margin, mirror-margin, and pagination checks (Scope 4).
    #[serde(rename_all = "camelCase")]
    PageSetup {
        /// Optional paper size constraint.
        #[serde(default)]
        paper: Option<Box<PaperSpec>>,
        /// Optional margin constraint.
        #[serde(default)]
        margins: Option<Box<MarginsSpec>>,
        /// Optional page numbering placement/format constraint.
        #[serde(default)]
        page_numbering: Option<Box<PageNumberingSpec>>,
    },
    /// Required/ordered document zones and progressive heading numbering checks (Scope 4).
    #[serde(rename_all = "camelCase")]
    DocumentStructure {
        /// Required and/or ordered logical zones.
        #[serde(default)]
        required_zones: Vec<RequiredZoneSpec>,
        /// Heading numbering constraints.
        #[serde(default)]
        heading_numbering: Option<HeadingNumberingSpec>,
        /// Characters forbidden at the end of heading paragraphs (e.g. `['.', ':', ';']`).
        #[serde(default)]
        forbid_trailing_punctuation_on_headings: Vec<char>,
    },
    /// Cross-reference consistency across citations/bibliography, acronyms, and emphasis (Scope 4).
    #[serde(rename_all = "camelCase")]
    CrossReference {
        /// Cross-reference audit mode.
        mode: CrossReferenceMode,
        /// Target zone (e.g. bibliography zone for citations or emphasis consistency).
        #[serde(default)]
        zone: Option<String>,
        /// Bibliography zone override (alias for `zone` in `citationToBibliography`).
        #[serde(default)]
        bibliography_zone: Option<String>,
        /// Bounded regex extracting citation keys from body paragraphs.
        #[serde(default)]
        citation_regex: Option<String>,
        /// Bounded regex extracting entry keys from bibliography paragraphs.
        #[serde(default)]
        entry_key_regex: Option<String>,
        /// Include native OOXML/Zotero citation tags from `ParagraphComplianceInput`.
        #[serde(default = "default_true")]
        include_ooxml_and_zotero_citations: bool,
        /// Acronym allowlist exempt from `acronymFirstUse`.
        #[serde(default)]
        allowlist: Vec<String>,
        /// Candidate emphasis kinds checked by `consistentEmphasisInZone`.
        #[serde(default)]
        emphasis_kinds: Vec<EmphasisKind>,
    },
}

pub(super) const fn default_true() -> bool {
    true
}

const fn default_schema_version() -> u32 {
    1
}

/// Single declarative rule inside a [`ComplianceRulePack`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComplianceRuleDef {
    /// Stable rule identifier (e.g. `"compliance.en-US.typography.smart_quotes"`).
    pub id: String,
    /// Compliance domain (`writing`, `orthography`, `typography`, `layout`, or `structure`).
    pub domain: ComplianceDomain,
    /// Concise human-readable title shown in context menus (`"Correct {title} rule"`).
    pub title: String,
    /// Explanation of the rule and rationale.
    pub description: String,
    /// Public style guide or W3C citation.
    pub source_ref: String,
    /// Diagnostic severity (`warning` by default).
    #[serde(default)]
    pub severity: ComplianceSeverity,
    /// Optional diagnostic message template supporting `{match}` and `{suggestion}`.
    #[serde(default)]
    pub message: Option<String>,
    /// Whether the rule is active by default when not overridden by `disabled_rules` / `enabled_rules`.
    #[serde(default = "default_true")]
    pub enabled_by_default: bool,
    /// Whether batch "Correct All Safe" may apply this rule without manual review.
    #[serde(default = "default_true")]
    pub auto_fix_safe: bool,
    /// Optional document zone/story/style scope filter.
    #[serde(default)]
    pub scope: Option<ComplianceRuleScope>,
    /// Optional bounded regex exclusions suppressing false positives on matched slices.
    #[serde(default)]
    pub exclude_patterns: Vec<String>,
    /// Declarative matcher configuration.
    pub matcher: ComplianceMatcher,
}

/// Reusable language-scoped (or `"*"` global) package of compliance rules.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComplianceRulePack {
    /// Schema version (`1` or `2`).
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    /// Stable pack slug identifier (e.g. `"compliance.en-US"`, `"abnt.academic-2023"`).
    pub id: String,
    /// Optional human-readable display name (defaults to `id` when empty).
    #[serde(default)]
    pub name: String,
    /// Optional summary description of the pack.
    #[serde(default)]
    pub description: String,
    /// Canonical BCP-47 language tag (e.g. `"en-US"`, `"ar"`, `"zh-CN"`) or `"*"`.
    pub language: String,
    /// Combination semantics (`replace`, `extend`, or `additive`).
    #[serde(default)]
    pub mode: CompliancePackMode,
    /// Base pack identifier required when `mode == CompliancePackMode::Extend`.
    #[serde(default)]
    pub extends: Option<String>,
    /// Whether this package is enabled by default before user overrides.
    #[serde(default = "default_true")]
    pub enabled_by_default: bool,
    /// Semantic version string.
    pub version: String,
    /// Cited public references and style guides.
    #[serde(default)]
    pub sources: Vec<String>,
    /// Optional declarative document zone selectors referenced by rule scopes.
    #[serde(default)]
    pub zones: BTreeMap<String, ZoneSelector>,
    /// Inherited rule IDs suppressed when `mode == CompliancePackMode::Extend`.
    #[serde(default)]
    pub disabled_rule_ids: Vec<String>,
    /// Rules contained in this package.
    #[serde(default)]
    pub rules: Vec<ComplianceRuleDef>,
}

/// Precompiled regex artifacts belonging to a single [`ComplianceRuleDef`].
#[derive(Debug, Clone, Default)]
pub struct CompiledRuleRegexes {
    /// Precompiled regex for [`ComplianceMatcher::Pattern`] or [`ComplianceMatcher::RunFormat`].
    pub matcher_regex: Option<Regex>,
    /// Precompiled citation key regex for [`ComplianceMatcher::CrossReference`].
    pub citation_regex: Option<Regex>,
    /// Precompiled bibliography entry key regex for [`ComplianceMatcher::CrossReference`].
    pub entry_key_regex: Option<Regex>,
    /// Precompiled regexes for `exclude_patterns`.
    pub exclude_regexes: Vec<Regex>,
}

/// Precompiled regex artifacts belonging to a [`ZoneSelector`].
#[derive(Debug, Clone, Default)]
pub struct CompiledZoneRegexes {
    /// Opening heading regex for `SectionByHeading`.
    pub heading_regex: Option<Regex>,
    /// Closing heading regex for `SectionByHeading`.
    pub end_heading_regex: Option<Regex>,
    /// Closing paragraph regex for `SectionByHeading`.
    pub end_paragraph_regex: Option<Regex>,
    /// Paragraph text regex for `ParagraphPredicate`.
    pub text_regex: Option<Regex>,
}

/// Validated compliance rule pack together with its precompiled bounded regexes.
#[derive(Debug, Clone)]
pub struct CompiledCompliancePack {
    /// Parsed and normalized pack definition.
    pub pack: ComplianceRulePack,
    /// Precompiled regexes indexed in lockstep with `pack.rules`.
    pub rule_regexes: Vec<CompiledRuleRegexes>,
    /// Precompiled zone regexes keyed by zone name.
    pub zone_regexes: BTreeMap<String, CompiledZoneRegexes>,
}

impl CompiledCompliancePack {
    /// Returns the precompiled regexes for rule index `idx`, if any.
    #[must_use]
    pub fn regexes_for_rule(&self, idx: usize) -> Option<&CompiledRuleRegexes> {
        self.rule_regexes.get(idx)
    }

    /// Returns display name if non-empty, otherwise pack `id`.
    #[must_use]
    pub fn display_name(&self) -> &str {
        if self.pack.name.trim().is_empty() {
            &self.pack.id
        } else {
            &self.pack.name
        }
    }
}

/// Result returned by dry-run compliance pack validation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompliancePackValidationReport {
    /// Validated pack metadata summary.
    pub pack: CompliancePackInfo,
    /// Non-fatal warnings detected during validation.
    pub warnings: Vec<String>,
    /// Sample diagnostics produced when `sample_text` was supplied.
    pub sample_spans: Vec<ProofSpan>,
}
