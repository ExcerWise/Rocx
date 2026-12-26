#![forbid(unsafe_code)]

//! Linear-time Find/Replace with UTF-16 offset tracking and visible Word Count statistics.

use std::collections::{BTreeMap, BTreeSet};

use rocx_contracts::{
    FindMatchMode, FindScope, FontVariationCoord, MarkupFilter, MarkupViewMode, NodeId,
    OpenTypeFeatureSettings, PartId, RevisionId, WordCountMethod,
};
use rocx_layout::{
    BlockBox, CaretPosition, DocumentLayout, HighlightColor, ParagraphAlignment,
    ResolvedParagraphStyle, ResolvedRunStyle, RgbColor, StyleCascade, UnderlineStyle,
};
use rocx_review::{MAX_COMMENT_TEXT_BYTES, TrackedAuthoringEngine};
use rocx_store::{
    ADDITIVE_RUN_PROPERTIES, DocumentProtectionEdit, NodeKind, NoteKind, OoxmlElement, OoxmlNode,
    OoxmlPackage, OoxmlPart, OoxmlProperty, REL_TYPE_COMMENTS, REL_TYPE_ENDNOTES, REL_TYPE_FOOTER,
    REL_TYPE_FOOTNOTES, REL_TYPE_HEADER, SelectionMark, StoreRejection, StoryScope, TargetMode,
    TransactionOptions, TreeDocOp, TreePackageStore, XmlNamespace, is_valid_xml_text,
    list_comments, ops::find_element_in_part, part_name_key, read_document_protection,
    read_rpr_opentype, read_rpr_variations,
};
use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation;

use crate::commands::formatting::{
    extract_paragraph_d8, extract_run_elem_d8_props, is_xml_safe, remove_props,
    resolve_para_with_cascade, run_slices_in_range, selected_paragraphs, validate_hex_rgb,
};
use crate::commands::story_part_and_id;
use crate::error::CommandError;
use crate::limits::{MAX_CLIPBOARD_BYTES, MAX_FIND_MATCHES, MAX_FIND_PATTERN_BYTES};
use crate::markup_map::{
    BlockDelContext, ParagraphOffsetMap, block_del_context_in_part,
    project_paragraph_text_in_context, project_paragraph_text_in_part, step_block_del_context,
};
use crate::regex_engine::{CompiledRegex, RegexSpanMatch, expand_replacement_template};
use crate::selection::DocumentSelection;
use crate::session::{
    EditorSession, collect_visible_para_text, is_skipped_visible_elem, run_has_vanish,
};
use crate::word_count::count_words_in_text;

const MAX_WALK_DEPTH: usize = 256;
const MAX_INLINE_DEPTH: usize = 32;
const MAX_STYLE_ID_BYTES: usize = 256;
const MAX_COMMENT_AUTHOR_BYTES: usize = 256;

mod comment_searchable;
pub(crate) use self::comment_searchable::find_all_bounded;
use self::comment_searchable::{
    canonical_alignment_wml, collect_story_targets, default_wrap, find_all_internal,
    highlight_from_str, matches_resolved_color, normalize_color_hex_or_auto, parse_alignment_kind,
    validate_comment_text_bounds, validate_format_fields, validate_highlight_token,
    validate_story_replacement_text, validate_style_id_field,
};
pub use self::comment_searchable::{
    compute_selection_word_count, compute_word_count, find_all, find_next, replace_all,
    replace_match,
};

mod execute_single_plan;
use self::execute_single_plan::{
    build_replace_batches, commit_replace_all_atomically, execute_single_comment_replace,
    execute_single_story_replace, plan_match_in_part, prepare_comment_updates, scan_map_matches,
};

mod searchable_paragraph;
use self::searchable_paragraph::{
    apply_paragraph_replace_format_to_plans, apply_run_replace_format, build_searchable_paragraph,
    clamp_final_mark_in_store, collect_visible_story_paragraphs_for_mode, effective_run_r_style_id,
    elem_is_del_like, elem_is_ins_like, find_selected_or_next_match, pick_next_match,
    resolve_para_for_mode,
};

mod walk_searchable_elem;
use self::walk_searchable_elem::{
    compute_utf16_prefix_map, count_elem_tree, is_search_suppressed_elem,
    is_word_count_skipped_container, push_char_mapped, resolve_notes_part_for_count,
    scan_paragraph_matches, scan_with_matcher, walk_searchable_inline,
};
pub(crate) use self::walk_searchable_elem::{is_boundary, word_boundaries};

mod visible_slice_atom;
#[cfg(test)]
use self::visible_slice_atom::is_countable_note_element;
use self::visible_slice_atom::{
    accumulate_visible_text_stats, compute_selection_counts, count_block_lines, count_notes_part,
    split_in_notes_story, walk_cursor_split_elem,
};

/// Run and paragraph formatting/style criteria for Find operations.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct FindFormatFilter {
    /// Require bold (`true`) or non-bold (`false`) resolved formatting.
    pub bold: Option<bool>,
    /// Require italic (`true`) or non-italic (`false`) resolved formatting.
    pub italic: Option<bool>,
    /// Require underlined (`true`) or non-underlined (`false`) resolved formatting.
    pub underline: Option<bool>,
    /// Require strikethrough (`true`) or non-strikethrough (`false`) resolved formatting.
    pub strike: Option<bool>,
    /// Require case-insensitive resolved Latin font family match.
    pub font_family: Option<String>,
    /// Require resolved font size in points (`1.0..=1638.0`).
    pub font_size_pt: Option<f64>,
    /// Require resolved run color (`"auto"` or 6-hex RGB).
    pub color_hex: Option<String>,
    /// Require resolved highlight color (`"none"` or OOXML highlight name).
    pub highlight: Option<String>,
    /// Require resolved paragraph style ID (`w:pStyle`).
    pub para_style_id: Option<String>,
    /// Require resolved paragraph style ID matching any entry in this list (`w:pStyle`).
    #[serde(default)]
    pub para_style_ids: Option<Vec<String>>,
    /// Require run character style ID (`w:rStyle`).
    pub char_style_id: Option<String>,
    /// Require resolved paragraph horizontal alignment (`left`, `center`, `right`, `both`, `distribute`).
    pub alignment: Option<String>,
}

impl FindFormatFilter {
    /// Returns `true` when no formatting or style filters are specified.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        !self.has_run_criteria() && !self.has_para_criteria()
    }

    /// Validates all non-empty formatting and style criteria.
    pub fn validate(&self) -> Result<(), CommandError> {
        validate_format_fields(&self.as_fields_ref())?;
        if let Some(ref ids) = self.para_style_ids {
            if ids.len() > 128 {
                return Err(CommandError::BadRequest(
                    "`paraStyleIds` supports at most 128 entries".to_owned(),
                ));
            }
            for id in ids {
                validate_style_id_field("paraStyleIds", id)?;
            }
        }
        Ok(())
    }

    const fn has_run_criteria(&self) -> bool {
        self.bold.is_some()
            || self.italic.is_some()
            || self.underline.is_some()
            || self.strike.is_some()
            || self.font_family.is_some()
            || self.font_size_pt.is_some()
            || self.color_hex.is_some()
            || self.highlight.is_some()
            || self.char_style_id.is_some()
    }

    fn has_para_criteria(&self) -> bool {
        self.para_style_id.is_some()
            || self.para_style_ids.as_ref().is_some_and(|v| !v.is_empty())
            || self.alignment.is_some()
    }

    fn as_fields_ref(&self) -> FormatFieldsRef<'_> {
        FormatFieldsRef {
            font_family: self.font_family.as_deref(),
            font_size_pt: self.font_size_pt,
            color_hex: self.color_hex.as_deref(),
            highlight: self.highlight.as_deref(),
            para_style_id: self.para_style_id.as_deref(),
            char_style_id: self.char_style_id.as_deref(),
            alignment: self.alignment.as_deref(),
        }
    }

    fn matches_paragraph(&self, resolved: &ResolvedParagraphStyle) -> bool {
        let has_single = self.para_style_id.is_some();
        let has_multi = self.para_style_ids.as_ref().is_some_and(|v| !v.is_empty());
        if has_single || has_multi {
            let cur = resolved.style_id.as_deref();
            let single_ok = self
                .para_style_id
                .as_deref()
                .is_some_and(|target| cur == Some(target));
            let multi_ok = self
                .para_style_ids
                .as_ref()
                .is_some_and(|targets| targets.iter().any(|target| cur == Some(target.as_str())));
            if !single_ok && !multi_ok {
                return false;
            }
        }
        if let Some(ref target_align) = self.alignment {
            let Ok(expected) = parse_alignment_kind(target_align) else {
                return false;
            };
            if resolved.alignment != expected {
                return false;
            }
        }
        true
    }

    fn matches_run(&self, resolved: &ResolvedRunStyle, char_style_id: Option<&str>) -> bool {
        if let Some(b) = self.bold
            && resolved.is_bold() != b
        {
            return false;
        }
        if let Some(i) = self.italic
            && resolved.is_italic() != i
        {
            return false;
        }
        if let Some(u) = self.underline
            && (resolved.underline != UnderlineStyle::None) != u
        {
            return false;
        }
        if let Some(s) = self.strike
            && resolved.is_strike() != s
        {
            return false;
        }
        self.matches_run_extended(resolved, char_style_id)
    }

    fn matches_run_extended(
        &self,
        resolved: &ResolvedRunStyle,
        char_style_id: Option<&str>,
    ) -> bool {
        if let Some(ref fam) = self.font_family
            && !resolved
                .font_family
                .as_deref()
                .is_some_and(|f| f.eq_ignore_ascii_case(fam.trim()))
        {
            return false;
        }
        if let Some(sz) = self.font_size_pt
            && (f64::from(resolved.font_size_pt) - sz).abs() > 0.01
        {
            return false;
        }
        if let Some(ref c) = self.color_hex
            && !matches_resolved_color(c, resolved.color)
        {
            return false;
        }
        if let Some(ref h) = self.highlight
            && resolved.highlight != highlight_from_str(h)
        {
            return false;
        }
        if let Some(ref cs) = self.char_style_id {
            let matches_style = char_style_id == Some(cs.as_str())
                || (char_style_id.is_none() && cs == "DefaultParagraphFont");
            if !matches_style {
                return false;
            }
        }
        true
    }
}

/// Target formatting and style overrides applied when replacing a match.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct ReplaceFormatSpec {
    /// Set bold (`true`) or non-bold (`false`).
    pub bold: Option<bool>,
    /// Set italic (`true`) or non-italic (`false`).
    pub italic: Option<bool>,
    /// Set single underline (`true`) or remove underline (`false`).
    pub underline: Option<bool>,
    /// Set strikethrough (`true`) or remove strikethrough (`false`).
    pub strike: Option<bool>,
    /// Set Latin/EastAsian/CS font family (`w:rFonts`).
    pub font_family: Option<String>,
    /// Set font size in points (`w:sz`/`w:szCs`, `1.0..=1638.0`).
    pub font_size_pt: Option<f64>,
    /// Set text color (`"auto"` or 6-hex RGB).
    pub color_hex: Option<String>,
    /// Set highlight color (`"none"` or OOXML highlight name).
    pub highlight: Option<String>,
    /// Set paragraph style ID (`w:pStyle`).
    pub para_style_id: Option<String>,
    /// Set run character style ID (`w:rStyle`).
    pub char_style_id: Option<String>,
    /// Set paragraph horizontal alignment (`w:jc`).
    pub alignment: Option<String>,
}

impl ReplaceFormatSpec {
    /// Returns `true` when no formatting or style overrides are specified.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        !self.has_run_overrides() && !self.has_para_overrides()
    }

    /// Validates all non-empty formatting and style overrides.
    pub fn validate(&self) -> Result<(), CommandError> {
        validate_format_fields(&self.as_fields_ref())
    }

    const fn has_run_overrides(&self) -> bool {
        self.bold.is_some()
            || self.italic.is_some()
            || self.underline.is_some()
            || self.strike.is_some()
            || self.font_family.is_some()
            || self.font_size_pt.is_some()
            || self.color_hex.is_some()
            || self.highlight.is_some()
            || self.char_style_id.is_some()
    }

    const fn has_para_overrides(&self) -> bool {
        self.para_style_id.is_some() || self.alignment.is_some()
    }

    fn as_fields_ref(&self) -> FormatFieldsRef<'_> {
        FormatFieldsRef {
            font_family: self.font_family.as_deref(),
            font_size_pt: self.font_size_pt,
            color_hex: self.color_hex.as_deref(),
            highlight: self.highlight.as_deref(),
            para_style_id: self.para_style_id.as_deref(),
            char_style_id: self.char_style_id.as_deref(),
            alignment: self.alignment.as_deref(),
        }
    }
}

/// Search options for linear-time document Find and Replace operations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct FindOptions {
    /// Require case-sensitive matching when `true`; otherwise use Unicode case folding.
    #[serde(default)]
    pub match_case: bool,
    /// Require UAX #29 whole-word boundaries on both ends of each match.
    #[serde(default)]
    pub whole_word: bool,
    /// Wrap [`find_next`] past document end back to the first match.
    #[serde(default = "default_wrap")]
    pub wrap: bool,
    /// Restrict search to a specific [`StoryScope`]; defaults to the active selection's story.
    #[serde(default)]
    pub story: Option<StoryScope>,
    /// Pattern matching mode (`Literal`, `Regex`, or `Wildcard`).
    #[serde(default)]
    pub match_mode: FindMatchMode,
    /// Document search scope (`ActiveStory`, `AllStories`, `Comments`, or `DocumentAndComments`).
    #[serde(default)]
    pub scope: FindScope,
    /// Optional formatting and style filter criteria.
    #[serde(default)]
    pub find_format: Option<FindFormatFilter>,
    /// Optional formatting and style overrides applied when replacing matches.
    #[serde(default)]
    pub replace_format: Option<ReplaceFormatSpec>,
    /// Optional comment author filter when searching comments.
    #[serde(default)]
    pub comment_author: Option<String>,
}

impl Default for FindOptions {
    fn default() -> Self {
        Self {
            match_case: false,
            whole_word: false,
            wrap: true,
            story: None,
            match_mode: FindMatchMode::Literal,
            scope: FindScope::ActiveStory,
            find_format: None,
            replace_format: None,
            comment_author: None,
        }
    }
}

/// One matched substring span located inside a story paragraph or comment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FindMatch {
    /// Story containing the match.
    pub story: StoryScope,
    /// Package part containing the paragraph or comment.
    pub part_id: PartId,
    /// Matched paragraph [`NodeId`].
    pub paragraph_id: NodeId,
    /// Inclusive UTF-16 start offset within the active markup projection.
    pub start_utf16: usize,
    /// Exclusive UTF-16 end offset within the active markup projection.
    pub end_utf16: usize,
    /// Original matched substring text in the document.
    pub matched_text: String,
    /// Full projected paragraph or comment text for UI snippet preview.
    pub paragraph_text: String,
    /// Comment `w:id` when this match comes from `word/comments.xml`.
    #[serde(default)]
    pub comment_id: Option<String>,
    /// Comment author (`w:author`) when this match comes from `word/comments.xml`.
    #[serde(default)]
    pub comment_author: Option<String>,
    /// Captured regex/wildcard group texts (`$1`..`$9`).
    #[serde(default)]
    pub captures: Vec<String>,
}

/// Summary returned after an atomic `replace_all` transaction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplaceReport {
    /// Number of matches replaced inside the single atomic undo group.
    pub replaced_count: usize,
    /// `true` when document matches exceeded `MAX_FIND_MATCHES` and stopped at the cap.
    pub truncated: bool,
    /// Resulting store [`RevisionId`].
    pub revision: RevisionId,
}

/// Visible word, character, paragraph, line, cursor-split, and selection statistics (excluding `<w:vanish/>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WordCountStats {
    /// Total UAX #29 Unicode words across the document body (plus notes when included).
    pub words: usize,
    /// Total visible characters including spaces in the document body (plus notes when included).
    pub chars_with_spaces: usize,
    /// Total visible non-whitespace characters in the document body (plus notes when included).
    pub chars_no_spaces: usize,
    /// Total visible paragraphs in the document body (plus notes when included).
    pub paragraphs: usize,
    /// Cached laid-out page count (`0` until layout runs).
    pub pages: usize,
    /// Total visual lines in cached layout (or visible line-break fallback before layout).
    pub lines: usize,
    /// Whether footnotes and endnotes were included in document totals.
    pub include_footnotes_endnotes: bool,
    /// Total UAX #29 words before the active cursor position.
    pub words_before_cursor: usize,
    /// Total UAX #29 words after the active cursor position.
    pub words_after_cursor: usize,
    /// Total visible characters including spaces before the active cursor position.
    pub chars_before_cursor: usize,
    /// Total visible characters including spaces after the active cursor position.
    pub chars_after_cursor: usize,
    /// Total UAX #29 words within the active selection (`0` when collapsed).
    pub selection_words: usize,
    /// Total visible characters including spaces within the active selection.
    pub selection_chars_with_spaces: usize,
    /// Total visible non-whitespace characters within the active selection.
    pub selection_chars_no_spaces: usize,
    /// Paragraphs touched by the active non-collapsed selection (`0` when collapsed).
    pub selection_paragraphs: usize,
    /// `true` when the active selection covers non-collapsed text or table cells.
    pub has_selection: bool,
    /// Word counting method used to compute word counts in this report.
    #[serde(default)]
    pub method: WordCountMethod,
}

/// Computes visible document and selection statistics using the session's default word count method.
#[must_use]
pub fn word_count_with_options(session: &EditorSession, include_notes: bool) -> WordCountStats {
    word_count_with_method(session, include_notes, session.word_count_method())
}

/// Computes visible document and selection statistics with an explicit [`WordCountMethod`].
#[must_use]
pub fn word_count_with_method(
    session: &EditorSession,
    include_notes: bool,
    method: WordCountMethod,
) -> WordCountStats {
    let mut scratch = String::new();
    let mut body = CountTotals::default();
    count_elem_tree(
        &session.package().main_part().root,
        0,
        method,
        &mut scratch,
        &mut body,
    );

    let mut footnotes = CountTotals::default();
    let mut endnotes = CountTotals::default();
    if include_notes {
        if let Some(part) = resolve_notes_part_for_count(session.package(), NoteKind::Footnote) {
            count_notes_part(part, "footnote", method, &mut scratch, &mut footnotes);
        }
        if let Some(part) = resolve_notes_part_for_count(session.package(), NoteKind::Endnote) {
            count_notes_part(part, "endnote", method, &mut scratch, &mut endnotes);
        }
    }

    let mut doc = body;
    doc.add_assign(footnotes);
    doc.add_assign(endnotes);

    let split = compute_cursor_split(session, include_notes, method, body, footnotes, endnotes);
    let sel = compute_selection_counts(session, method, &mut scratch);
    let lines = session
        .cached_layout()
        .map_or(doc.lines, |l| count_layout_lines(l, include_notes))
        .max(doc.paragraphs);

    WordCountStats {
        words: doc.words,
        chars_with_spaces: doc.chars_with_spaces,
        chars_no_spaces: doc.chars_no_spaces,
        paragraphs: doc.paragraphs,
        pages: session.cached_layout().map_or(0, |l| l.pages.len()),
        lines,
        include_footnotes_endnotes: include_notes,
        words_before_cursor: split.before.words,
        words_after_cursor: split.after.words,
        chars_before_cursor: split.before.chars_with_spaces,
        chars_after_cursor: split.after.chars_with_spaces,
        selection_words: sel.totals.words,
        selection_chars_with_spaces: sel.totals.chars_with_spaces,
        selection_chars_no_spaces: sel.totals.chars_no_spaces,
        selection_paragraphs: sel.totals.paragraphs,
        has_selection: sel.has_selection,
        method,
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct CountTotals {
    words: usize,
    chars_with_spaces: usize,
    chars_no_spaces: usize,
    paragraphs: usize,
    lines: usize,
}

impl CountTotals {
    fn add_assign(&mut self, other: Self) {
        self.words = self.words.saturating_add(other.words);
        self.chars_with_spaces = self
            .chars_with_spaces
            .saturating_add(other.chars_with_spaces);
        self.chars_no_spaces = self.chars_no_spaces.saturating_add(other.chars_no_spaces);
        self.paragraphs = self.paragraphs.saturating_add(other.paragraphs);
        self.lines = self.lines.saturating_add(other.lines);
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct SelectionCountResult {
    totals: CountTotals,
    has_selection: bool,
}

struct FormatFieldsRef<'a> {
    font_family: Option<&'a str>,
    font_size_pt: Option<f64>,
    color_hex: Option<&'a str>,
    highlight: Option<&'a str>,
    para_style_id: Option<&'a str>,
    char_style_id: Option<&'a str>,
    alignment: Option<&'a str>,
}

enum SearchMatcher<'a> {
    FormatOnly,
    Literal(CompiledPattern<'a>),
    Regex(CompiledRegex),
}

impl<'a> SearchMatcher<'a> {
    fn compile(pattern: &'a str, options: &FindOptions) -> Result<Self, CommandError> {
        if pattern.is_empty() {
            return Ok(Self::FormatOnly);
        }
        match options.match_mode {
            FindMatchMode::Literal => Ok(Self::Literal(CompiledPattern::new(
                pattern,
                options.match_case,
                options.whole_word,
            ))),
            FindMatchMode::Regex | FindMatchMode::Wildcard => {
                let re = CompiledRegex::compile(pattern, options.match_mode, options.match_case)?;
                Ok(Self::Regex(re))
            }
        }
    }
}

struct InternalMatch {
    hit: FindMatch,
    expanded_replacement: String,
}

struct ParaFormatContext<'a> {
    cascade: &'a StyleCascade,
    filter: Option<&'a FindFormatFilter>,
}

struct SearchProjContext<'a> {
    story: &'a StoryScope,
    part_id: &'a PartId,
    mode: MarkupViewMode,
    filter: &'a MarkupFilter,
    format_ctx: Option<ParaFormatContext<'a>>,
    replacement_template: Option<&'a str>,
    match_mode: FindMatchMode,
    whole_word: bool,
}

struct ReplacePlan {
    story: StoryScope,
    part_id: PartId,
    paragraph_id: NodeId,
    final_ranges: Vec<(usize, usize)>,
    insert_offset: usize,
    expanded_replacement: String,
    is_format_only: bool,
}

#[derive(Clone)]
struct CommentSpanEdit {
    start_utf16: usize,
    end_utf16: usize,
    replacement: String,
}

struct CommentReplaceBatch {
    comment_id: String,
    edits: Vec<CommentSpanEdit>,
}

struct ReplaceBatches {
    story_plans: Vec<ReplacePlan>,
    comment_batches: Vec<CommentReplaceBatch>,
}

struct CommentScanContext<'a> {
    cascade: Option<&'a StyleCascade>,
    format_filter: Option<&'a FindFormatFilter>,
    author_filter: Option<&'a str>,
    matcher: &'a SearchMatcher<'a>,
    replacement_template: Option<&'a str>,
    match_mode: FindMatchMode,
    whole_word: bool,
}

struct CommentMatchTarget<'a> {
    part_id: &'a PartId,
    paragraph_id: NodeId,
    comment_id: &'a str,
    comment_author: &'a str,
    ctx: &'a CommentScanContext<'a>,
}

struct RunFormatSnapshot {
    d8_and_additive: Vec<OoxmlProperty>,
    opentype: OpenTypeFeatureSettings,
    variations: Vec<FontVariationCoord>,
}

struct RunReplaceTarget<'a> {
    story: &'a StoryScope,
    part_id: &'a PartId,
    paragraph_id: NodeId,
    start: usize,
    end: usize,
}

trait HasFindMatch {
    fn find_match(&self) -> &FindMatch;
}

impl HasFindMatch for FindMatch {
    fn find_match(&self) -> &FindMatch {
        self
    }
}

impl HasFindMatch for InternalMatch {
    fn find_match(&self) -> &FindMatch {
        &self.hit
    }
}

struct CompiledPattern<'a> {
    raw: &'a str,
    folded: String,
    match_case: bool,
    whole_word: bool,
}

impl<'a> CompiledPattern<'a> {
    fn new(raw: &'a str, match_case: bool, whole_word: bool) -> Self {
        let folded = if match_case {
            String::new()
        } else {
            let mut out = String::with_capacity(raw.len());
            for ch in raw.chars() {
                for lc in ch.to_lowercase() {
                    out.push(lc);
                }
            }
            out
        };
        Self {
            raw,
            folded,
            match_case,
            whole_word,
        }
    }
}

struct VisibleParagraphMap {
    projected_full: String,
    searchable: String,
    orig_byte_to_proj_u16: Vec<usize>,
    has_vanish_or_synth: bool,
    synth_sentinel_bytes: BTreeSet<usize>,
    matching_byte_spans: Vec<(usize, usize)>,
    has_run_filter: bool,
    para_matches: bool,
}

struct SearchWalkState<'a> {
    mode: MarkupViewMode,
    filter: &'a MarkupFilter,
    searchable: &'a mut String,
    mapped_u16: &'a mut Vec<usize>,
    synth_sentinel_bytes: &'a mut BTreeSet<usize>,
    matching_byte_spans: &'a mut Vec<(usize, usize)>,
    cursor_u16: &'a mut usize,
    collect_spans: bool,
    format_ctx: Option<&'a ParaFormatContext<'a>>,
    para_resolved: Option<&'a ResolvedParagraphStyle>,
}

struct MatchOutputMeta<'a> {
    story: &'a StoryScope,
    part_id: &'a PartId,
    paragraph_id: NodeId,
    comment_id: Option<&'a str>,
    comment_author: Option<&'a str>,
    replacement_template: Option<&'a str>,
    match_mode: FindMatchMode,
    whole_word: bool,
}

struct FoldedText {
    folded: String,
    byte_to_orig_byte_start: Vec<usize>,
    char_boundary_valid: Vec<bool>,
}

fn count_layout_lines(layout: &DocumentLayout, include_notes: bool) -> usize {
    let mut lines = 0usize;
    for page in layout.pages.iter() {
        for col in page.columns.iter() {
            lines = lines.saturating_add(count_block_lines(&col.blocks));
        }
        if include_notes {
            lines = lines.saturating_add(count_block_lines(&page.footnotes));
            lines = lines.saturating_add(count_block_lines(&page.endnotes));
        }
    }
    lines
}

#[derive(Debug, Clone, Copy, Default)]
struct CursorSplitResult {
    before: CountTotals,
    after: CountTotals,
}

struct CursorSplitCtx<'a> {
    part: &'a OoxmlPart,
    cursor_para: NodeId,
    cursor_utf16: u32,
    mode: MarkupViewMode,
    filter: &'a MarkupFilter,
    method: WordCountMethod,
    seen_cursor: bool,
    before: CountTotals,
    after: CountTotals,
    scratch: String,
}

impl<'a> CursorSplitCtx<'a> {
    fn new(
        part: &'a OoxmlPart,
        cursor: &CaretPosition,
        session: &'a EditorSession,
        method: WordCountMethod,
    ) -> Self {
        Self {
            part,
            cursor_para: cursor.paragraph_id,
            cursor_utf16: cursor.utf16_offset,
            mode: session.markup_mode(),
            filter: session.markup_filter(),
            method,
            seen_cursor: false,
            before: CountTotals::default(),
            after: CountTotals::default(),
            scratch: String::new(),
        }
    }
}

fn compute_cursor_split(
    session: &EditorSession,
    include_notes: bool,
    method: WordCountMethod,
    body: CountTotals,
    footnotes: CountTotals,
    endnotes: CountTotals,
) -> CursorSplitResult {
    let story = session.selection().story();
    let focus = session.selection().focus();
    match story {
        StoryScope::Body => {
            let mut ctx =
                CursorSplitCtx::new(session.package().main_part(), &focus, session, method);
            walk_cursor_split_elem(&session.package().main_part().root, 0, &mut ctx);
            if !ctx.seen_cursor {
                let mut after = body;
                if include_notes {
                    after.add_assign(footnotes);
                    after.add_assign(endnotes);
                }
                return CursorSplitResult {
                    before: CountTotals::default(),
                    after,
                };
            }
            if include_notes {
                ctx.after.add_assign(footnotes);
                ctx.after.add_assign(endnotes);
            }
            CursorSplitResult {
                before: ctx.before,
                after: ctx.after,
            }
        }
        StoryScope::NotesPart { note_kind } if include_notes => split_in_notes_story(
            session, *note_kind, &focus, method, body, footnotes, endnotes,
        ),
        _ => {
            let mut after = body;
            if include_notes {
                after.add_assign(footnotes);
                after.add_assign(endnotes);
            }
            CursorSplitResult {
                before: CountTotals::default(),
                after,
            }
        }
    }
}

#[cfg(test)]
mod tests;
