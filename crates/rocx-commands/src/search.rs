#![forbid(unsafe_code)]

//! Linear-time Find/Replace with UTF-16 offset tracking and visible Word Count statistics.

use std::collections::{BTreeMap, BTreeSet};

use rocx_contracts::{
    FindMatchMode, FindScope, FontVariationCoord, MarkupFilter, MarkupViewMode, NodeId,
    OpenTypeFeatureSettings, PartId, RevisionId,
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

const MAX_WALK_DEPTH: usize = 256;
const MAX_INLINE_DEPTH: usize = 32;
const MAX_STYLE_ID_BYTES: usize = 256;
const MAX_COMMENT_AUTHOR_BYTES: usize = 256;

const fn default_wrap() -> bool {
    true
}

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
}

/// Finds all non-overlapping occurrences of `pattern` in linear time, capped at `MAX_FIND_MATCHES`.
pub fn find_all(
    session: &EditorSession,
    pattern: &str,
    options: &FindOptions,
) -> Result<Vec<FindMatch>, CommandError> {
    let (matches, _) = find_all_bounded(session, pattern, options)?;
    Ok(matches)
}

/// Internal helper returning `(matches, truncated_at_cap)`.
pub(crate) fn find_all_bounded(
    session: &EditorSession,
    pattern: &str,
    options: &FindOptions,
) -> Result<(Vec<FindMatch>, bool), CommandError> {
    let (internal, truncated) = find_all_internal(session, pattern, None, options)?;
    Ok((internal.into_iter().map(|m| m.hit).collect(), truncated))
}

/// Finds the next occurrence of `pattern` after the active selection, wrapping if `options.wrap` is set.
pub fn find_next(
    session: &EditorSession,
    pattern: &str,
    options: &FindOptions,
) -> Result<Option<FindMatch>, CommandError> {
    let (matches, _) = find_all_bounded(session, pattern, options)?;
    Ok(pick_next_match(session, options, matches, |_| true))
}

/// Replaces the currently selected match or the next match found after the selection.
pub fn replace_match(
    session: &mut EditorSession,
    pattern: &str,
    replacement: &str,
    options: &FindOptions,
) -> Result<Option<FindMatch>, CommandError> {
    validate_replace_inputs(pattern, replacement, options)?;
    ensure_mutation_allowed(session.package(), options.scope)?;
    flush_ime_if_active(session)?;

    let target = find_selected_or_next_match(session, pattern, replacement, options)?;
    let Some(matched) = target else {
        return Ok(None);
    };
    if matched.hit.comment_id.is_some() {
        return execute_single_comment_replace(session, &matched);
    }
    execute_single_story_replace(session, &matched, replacement, options)
}

/// Atomically replaces all matches (up to `MAX_FIND_MATCHES`) in one single undo step.
pub fn replace_all(
    session: &mut EditorSession,
    pattern: &str,
    replacement: &str,
    options: &FindOptions,
) -> Result<ReplaceReport, CommandError> {
    validate_replace_inputs(pattern, replacement, options)?;
    ensure_mutation_allowed(session.package(), options.scope)?;
    flush_ime_if_active(session)?;

    let (matches, truncated) = find_all_internal(session, pattern, Some(replacement), options)?;
    let batches = build_replace_batches(
        session,
        matches,
        replacement,
        options.replace_format.as_ref(),
    )?;
    let comment_updates = prepare_comment_updates(session.package(), &batches.comment_batches)?;
    let replaced_count = batches.story_plans.len()
        + batches
            .comment_batches
            .iter()
            .map(|b| b.edits.len())
            .sum::<usize>();
    if replaced_count == 0 {
        return Ok(ReplaceReport {
            replaced_count: 0,
            truncated,
            revision: session.store().revision(),
        });
    }

    commit_replace_all_atomically(
        session,
        &batches.story_plans,
        &comment_updates,
        options.replace_format.as_ref(),
    )?;

    Ok(ReplaceReport {
        replaced_count,
        truncated,
        revision: session.store().revision(),
    })
}

/// Computes visible document and selection word/character/paragraph counts including footnotes/endnotes, excluding `<w:vanish/>`.
#[must_use]
pub fn compute_word_count(session: &EditorSession) -> WordCountStats {
    word_count_with_options(session, true)
}

/// Computes visible document and selection statistics with optional footnote/endnote inclusion.
#[must_use]
pub fn word_count_with_options(session: &EditorSession, include_notes: bool) -> WordCountStats {
    let mut scratch = String::new();
    let mut body = CountTotals::default();
    count_elem_tree(
        &session.package().main_part().root,
        0,
        &mut scratch,
        &mut body,
    );

    let mut footnotes = CountTotals::default();
    let mut endnotes = CountTotals::default();
    if include_notes {
        if let Some(part) = resolve_notes_part_for_count(session.package(), NoteKind::Footnote) {
            count_notes_part(part, "footnote", &mut scratch, &mut footnotes);
        }
        if let Some(part) = resolve_notes_part_for_count(session.package(), NoteKind::Endnote) {
            count_notes_part(part, "endnote", &mut scratch, &mut endnotes);
        }
    }

    let mut doc = body;
    doc.add_assign(footnotes);
    doc.add_assign(endnotes);

    let split = compute_cursor_split(session, include_notes, body, footnotes, endnotes);
    let sel = compute_selection_counts(session, &mut scratch);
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
    }
}

/// Recomputes only selection word/character/paragraph counts against cached document totals.
#[must_use]
pub fn compute_selection_word_count(
    session: &EditorSession,
    base: &WordCountStats,
) -> WordCountStats {
    let mut scratch = String::new();
    let sel = compute_selection_counts(session, &mut scratch);
    let mut updated = *base;
    updated.selection_words = sel.totals.words;
    updated.selection_chars_with_spaces = sel.totals.chars_with_spaces;
    updated.selection_chars_no_spaces = sel.totals.chars_no_spaces;
    updated.selection_paragraphs = sel.totals.paragraphs;
    updated.has_selection = sel.has_selection;
    updated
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

fn validate_format_fields(fields: &FormatFieldsRef<'_>) -> Result<(), CommandError> {
    if let Some(fam) = fields.font_family {
        let trimmed = fam.trim();
        if trimmed.is_empty() || trimmed.len() > MAX_STYLE_ID_BYTES || !is_xml_safe(trimmed) {
            return Err(CommandError::BadRequest(
                "invalid fontFamily in format options".to_owned(),
            ));
        }
    }
    if let Some(pt) = fields.font_size_pt
        && (!pt.is_finite() || !(1.0..=1638.0).contains(&pt))
    {
        return Err(CommandError::BadRequest(
            "fontSizePt must be within 1.0..=1638.0".to_owned(),
        ));
    }
    if let Some(color) = fields.color_hex {
        let _ = normalize_color_hex_or_auto(color)?;
    }
    if let Some(hl) = fields.highlight {
        let _ = validate_highlight_token(hl)?;
    }
    if let Some(p_style) = fields.para_style_id {
        validate_style_id_field("paraStyleId", p_style)?;
    }
    if let Some(c_style) = fields.char_style_id {
        validate_style_id_field("charStyleId", c_style)?;
    }
    if let Some(align) = fields.alignment {
        let _ = canonical_alignment_wml(align)?;
    }
    Ok(())
}

fn validate_style_id_field(field: &str, value: &str) -> Result<(), CommandError> {
    if value.is_empty() || value.len() > MAX_STYLE_ID_BYTES || !is_xml_safe(value) {
        return Err(CommandError::BadRequest(format!(
            "invalid `{field}` in format options"
        )));
    }
    Ok(())
}

fn normalize_color_hex_or_auto(raw: &str) -> Result<String, CommandError> {
    if raw.eq_ignore_ascii_case("auto") {
        return Ok("auto".to_owned());
    }
    validate_hex_rgb(raw)
}

fn matches_resolved_color(target: &str, resolved: Option<RgbColor>) -> bool {
    if target.eq_ignore_ascii_case("auto") {
        return resolved.is_none();
    }
    normalize_color_hex_or_auto(target)
        .ok()
        .and_then(|hex| RgbColor::from_hex(&hex))
        .is_some_and(|rgb| resolved == Some(rgb))
}

fn validate_highlight_token(raw: &str) -> Result<&'static str, CommandError> {
    match raw {
        "none" => Ok("none"),
        "black" => Ok("black"),
        "blue" => Ok("blue"),
        "cyan" => Ok("cyan"),
        "green" => Ok("green"),
        "magenta" => Ok("magenta"),
        "red" => Ok("red"),
        "yellow" => Ok("yellow"),
        "white" => Ok("white"),
        "darkBlue" => Ok("darkBlue"),
        "darkCyan" => Ok("darkCyan"),
        "darkGreen" => Ok("darkGreen"),
        "darkMagenta" => Ok("darkMagenta"),
        "darkRed" => Ok("darkRed"),
        "darkYellow" => Ok("darkYellow"),
        "darkGray" => Ok("darkGray"),
        "lightGray" => Ok("lightGray"),
        _ => Err(CommandError::BadRequest(format!(
            "unsupported highlight color `{raw}`"
        ))),
    }
}

fn highlight_from_str(raw: &str) -> HighlightColor {
    match raw {
        "black" => HighlightColor::Black,
        "blue" => HighlightColor::Blue,
        "cyan" => HighlightColor::Cyan,
        "green" => HighlightColor::Green,
        "magenta" => HighlightColor::Magenta,
        "red" => HighlightColor::Red,
        "yellow" => HighlightColor::Yellow,
        "white" => HighlightColor::White,
        "darkBlue" => HighlightColor::DarkBlue,
        "darkCyan" => HighlightColor::DarkCyan,
        "darkGreen" => HighlightColor::DarkGreen,
        "darkMagenta" => HighlightColor::DarkMagenta,
        "darkRed" => HighlightColor::DarkRed,
        "darkYellow" => HighlightColor::DarkYellow,
        "darkGray" => HighlightColor::DarkGray,
        "lightGray" => HighlightColor::LightGray,
        _ => HighlightColor::None,
    }
}

fn parse_alignment_kind(raw: &str) -> Result<ParagraphAlignment, CommandError> {
    match raw {
        "left" | "start" => Ok(ParagraphAlignment::Left),
        "center" => Ok(ParagraphAlignment::Center),
        "right" | "end" => Ok(ParagraphAlignment::Right),
        "both" | "justify" => Ok(ParagraphAlignment::Both),
        "distribute" => Ok(ParagraphAlignment::Distribute),
        "lowKashida" => Ok(ParagraphAlignment::LowKashida),
        "mediumKashida" => Ok(ParagraphAlignment::MediumKashida),
        "highKashida" => Ok(ParagraphAlignment::HighKashida),
        "thaiDistribute" => Ok(ParagraphAlignment::ThaiDistribute),
        _ => Err(CommandError::BadRequest(format!(
            "unsupported paragraph alignment `{raw}`"
        ))),
    }
}

fn canonical_alignment_wml(raw: &str) -> Result<&'static str, CommandError> {
    match parse_alignment_kind(raw)? {
        ParagraphAlignment::Left => Ok("left"),
        ParagraphAlignment::Center => Ok("center"),
        ParagraphAlignment::Right => Ok("right"),
        ParagraphAlignment::Both => Ok("both"),
        ParagraphAlignment::Distribute => Ok("distribute"),
        ParagraphAlignment::LowKashida => Ok("lowKashida"),
        ParagraphAlignment::MediumKashida => Ok("mediumKashida"),
        ParagraphAlignment::HighKashida => Ok("highKashida"),
        ParagraphAlignment::ThaiDistribute => Ok("thaiDistribute"),
    }
}

fn validate_find_args(pattern: &str, options: &FindOptions) -> Result<(), CommandError> {
    if let Some(ref fmt) = options.find_format {
        fmt.validate()?;
    }
    if let Some(ref repl_fmt) = options.replace_format {
        repl_fmt.validate()?;
    }
    if let Some(ref author) = options.comment_author
        && (author.len() > MAX_COMMENT_AUTHOR_BYTES || !is_xml_safe(author))
    {
        return Err(CommandError::BadRequest(
            "invalid commentAuthor filter".to_owned(),
        ));
    }
    let has_format = options.find_format.as_ref().is_some_and(|f| !f.is_empty());
    if pattern.is_empty() {
        if !has_format {
            return Err(CommandError::BadRequest(
                "search pattern cannot be empty".to_owned(),
            ));
        }
        return Ok(());
    }
    if pattern.len() > MAX_FIND_PATTERN_BYTES {
        return Err(CommandError::PayloadTooLarge(format!(
            "search pattern length {} exceeds {MAX_FIND_PATTERN_BYTES} bytes",
            pattern.len()
        )));
    }
    Ok(())
}

fn validate_story_replacement_text(replacement: &str) -> Result<(), CommandError> {
    if replacement.len() > MAX_CLIPBOARD_BYTES {
        return Err(CommandError::PayloadTooLarge(format!(
            "replacement text exceeds {MAX_CLIPBOARD_BYTES} bytes"
        )));
    }
    if !is_valid_xml_text(replacement) || replacement.contains(['\r', '\n']) {
        return Err(CommandError::BadRequest(
            "replacement text must be valid XML 1.0 text without CR/LF breaks".to_owned(),
        ));
    }
    Ok(())
}

fn validate_comment_text_bounds(text: &str) -> Result<(), CommandError> {
    if text.len() > MAX_COMMENT_TEXT_BYTES {
        return Err(CommandError::PayloadTooLarge(format!(
            "comment text exceeds {MAX_COMMENT_TEXT_BYTES} UTF-8 bytes"
        )));
    }
    if !is_valid_xml_text(text) || text.contains('\r') {
        return Err(CommandError::BadRequest(
            "comment text must be valid XML 1.0 text without CR".to_owned(),
        ));
    }
    Ok(())
}

fn validate_replace_inputs(
    pattern: &str,
    replacement: &str,
    options: &FindOptions,
) -> Result<(), CommandError> {
    validate_find_args(pattern, options)?;
    if options.scope == FindScope::Comments {
        validate_comment_text_bounds(replacement)?;
        if replacement.is_empty()
            && options
                .replace_format
                .as_ref()
                .is_some_and(|f| !f.is_empty())
        {
            return Err(CommandError::BadRequest(
                "formatting replacement is not supported in comment scope".to_owned(),
            ));
        }
    } else {
        validate_story_replacement_text(replacement)?;
    }
    Ok(())
}

fn ensure_mutation_allowed(pkg: &OoxmlPackage, scope: FindScope) -> Result<(), CommandError> {
    let prot = read_document_protection(pkg);
    if !prot.enforced {
        return Ok(());
    }
    match prot.edit {
        DocumentProtectionEdit::ReadOnly => {
            Err(CommandError::Rejected(StoreRejection::DocumentProtected))
        }
        DocumentProtectionEdit::Comments if scope != FindScope::Comments => {
            Err(CommandError::Rejected(StoreRejection::DocumentProtected))
        }
        DocumentProtectionEdit::None
        | DocumentProtectionEdit::Comments
        | DocumentProtectionEdit::TrackedChanges
        | DocumentProtectionEdit::Forms => Ok(()),
    }
}

fn flush_ime_if_active(session: &mut EditorSession) -> Result<(), CommandError> {
    if session.ime().active().is_some() {
        let _ = session.commit_ime_composition(None)?;
    }
    Ok(())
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

fn find_all_internal(
    session: &EditorSession,
    pattern: &str,
    replacement_template: Option<&str>,
    options: &FindOptions,
) -> Result<(Vec<InternalMatch>, bool), CommandError> {
    validate_find_args(pattern, options)?;
    let matcher = SearchMatcher::compile(pattern, options)?;
    let cascade_opt = options
        .find_format
        .as_ref()
        .filter(|f| !f.is_empty())
        .map(|_| session.style_cascade());
    let format_filter = options.find_format.as_ref().filter(|f| !f.is_empty());
    let mut matches = Vec::new();
    let mut truncated = false;
    let mut total_steps = 0usize;

    let story_targets = collect_story_targets(session, options)?;
    for (story, part_id) in story_targets {
        let Some(part) = session.package().part(&part_id) else {
            continue;
        };
        let format_ctx = cascade_opt.as_ref().map(|c| ParaFormatContext {
            cascade: c,
            filter: format_filter,
        });
        let ctx = SearchProjContext {
            story: &story,
            part_id: &part_id,
            mode: session.markup_mode(),
            filter: session.markup_filter(),
            format_ctx,
            replacement_template,
            match_mode: options.match_mode,
            whole_word: options.whole_word,
        };
        if scan_story_part(&ctx, part, &matcher, &mut total_steps, &mut matches)? {
            truncated = true;
            break;
        }
    }

    if !truncated
        && matches!(
            options.scope,
            FindScope::Comments | FindScope::DocumentAndComments
        )
    {
        let comment_ctx = CommentScanContext {
            cascade: cascade_opt.as_deref(),
            format_filter,
            author_filter: options.comment_author.as_deref(),
            matcher: &matcher,
            replacement_template,
            match_mode: options.match_mode,
            whole_word: options.whole_word,
        };
        if scan_comments_matches(
            session.package(),
            &comment_ctx,
            &mut total_steps,
            &mut matches,
        )? {
            truncated = true;
        }
    }

    Ok((matches, truncated))
}

fn collect_story_targets(
    session: &EditorSession,
    options: &FindOptions,
) -> Result<Vec<(StoryScope, PartId)>, CommandError> {
    let pkg = session.package();
    match options.scope {
        FindScope::Comments => Ok(Vec::new()),
        FindScope::ActiveStory => {
            let story = options
                .story
                .clone()
                .unwrap_or_else(|| session.selection().story().clone());
            let (part_id, _) = story_part_and_id(pkg, &story).ok_or_else(|| {
                CommandError::BadRequest(format!("missing story part for `{story:?}`"))
            })?;
            Ok(vec![(story, part_id)])
        }
        FindScope::AllStories | FindScope::DocumentAndComments => Ok(collect_all_story_scopes(pkg)),
    }
}

fn collect_all_story_scopes(pkg: &OoxmlPackage) -> Vec<(StoryScope, PartId)> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    push_story_if_present(pkg, StoryScope::Body, &mut seen, &mut out);

    let main_id = pkg.main_part_id();
    for rel_type in [REL_TYPE_HEADER, REL_TYPE_FOOTER] {
        for rel in pkg.relationships().for_owner(Some(main_id)) {
            if rel.target_mode == TargetMode::Internal && rel.rel_type == rel_type {
                let scope = StoryScope::HeaderFooter {
                    rel_id: rel.id.clone(),
                };
                push_story_if_present(pkg, scope, &mut seen, &mut out);
            }
        }
    }
    push_story_if_present(
        pkg,
        StoryScope::NotesPart {
            note_kind: NoteKind::Footnote,
        },
        &mut seen,
        &mut out,
    );
    push_story_if_present(
        pkg,
        StoryScope::NotesPart {
            note_kind: NoteKind::Endnote,
        },
        &mut seen,
        &mut out,
    );
    out
}

fn push_story_if_present(
    pkg: &OoxmlPackage,
    scope: StoryScope,
    seen: &mut BTreeSet<String>,
    out: &mut Vec<(StoryScope, PartId)>,
) {
    if let Some((part_id, _)) = story_part_and_id(pkg, &scope)
        && seen.insert(part_name_key(part_id.as_str()))
    {
        out.push((scope, part_id));
    }
}

fn scan_story_part(
    ctx: &SearchProjContext<'_>,
    part: &OoxmlPart,
    matcher: &SearchMatcher<'_>,
    total_steps: &mut usize,
    out: &mut Vec<InternalMatch>,
) -> Result<bool, CommandError> {
    let mut para_entries = Vec::new();
    collect_visible_story_paragraphs_for_mode(
        &part.root,
        0,
        BlockDelContext::default(),
        ctx.mode,
        ctx.filter,
        &mut para_entries,
    );
    for (pid, allow_del) in para_entries {
        let Some(para) = find_element_in_part(part, pid) else {
            continue;
        };
        let remaining = MAX_FIND_MATCHES.saturating_sub(out.len());
        if scan_paragraph_matches(ctx, para, allow_del, matcher, remaining, total_steps, out)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn find_comments_part(pkg: &OoxmlPackage) -> Option<&OoxmlPart> {
    let main_id = pkg.main_part_id();
    for rel in pkg.relationships().for_owner(Some(main_id)) {
        if rel.rel_type == REL_TYPE_COMMENTS
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && let Some(part) = pkg.part(target)
        {
            return Some(part);
        }
    }
    PartId::new("word/comments.xml")
        .ok()
        .and_then(|id| pkg.part(&id))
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

fn scan_comments_matches(
    pkg: &OoxmlPackage,
    ctx: &CommentScanContext<'_>,
    total_steps: &mut usize,
    out: &mut Vec<InternalMatch>,
) -> Result<bool, CommandError> {
    let Some(comments_part) = find_comments_part(pkg) else {
        return Ok(false);
    };
    let elem_by_id = index_comment_elements(comments_part);
    let author_filter = ctx.author_filter.map(str::trim).filter(|s| !s.is_empty());

    for summary in list_comments(pkg) {
        if let Some(expected_author) = author_filter
            && summary.author.trim() != expected_author
        {
            continue;
        }
        let Some(comment_elem) = elem_by_id.get(summary.id.as_str()).copied() else {
            continue;
        };
        let para_id = first_comment_para_id(comment_elem);
        let map = build_comment_searchable_map(&summary.text, comment_elem, ctx);
        let remaining = MAX_FIND_MATCHES.saturating_sub(out.len());
        let mut raw_hits = Vec::new();
        let hit_cap = scan_map_matches(
            &CommentMatchTarget {
                part_id: &comments_part.part_id,
                paragraph_id: para_id,
                comment_id: &summary.id,
                comment_author: &summary.author,
                ctx,
            },
            &map,
            remaining,
            total_steps,
            &mut raw_hits,
        )?;
        out.extend(raw_hits);
        if hit_cap {
            return Ok(true);
        }
    }
    Ok(false)
}

fn index_comment_elements(comments_part: &OoxmlPart) -> BTreeMap<&str, &OoxmlElement> {
    let mut map = BTreeMap::new();
    for child in &comments_part.root.children {
        if let Some(elem) = child.as_element()
            && elem.kind == NodeKind::Comment
            && let Some(id) = elem.wml_attr("id")
        {
            map.entry(id).or_insert(elem.as_ref());
        }
    }
    map
}

fn first_comment_para_id(comment_elem: &OoxmlElement) -> NodeId {
    comment_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Paragraph)
        .map_or(comment_elem.id, |p| p.id)
}

fn build_comment_searchable_map(
    summary_text: &str,
    comment_elem: &OoxmlElement,
    ctx: &CommentScanContext<'_>,
) -> VisibleParagraphMap {
    let Some(filter) = ctx.format_filter else {
        return plain_visible_map(summary_text);
    };
    let Some(cascade) = ctx.cascade else {
        return plain_visible_map(summary_text);
    };
    let paras: Vec<&OoxmlElement> = comment_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::Paragraph)
        .map(std::ops::Deref::deref)
        .collect();
    if paras.is_empty() {
        return plain_visible_map(summary_text);
    }

    let mut searchable = String::with_capacity(summary_text.len());
    let mut mapped_u16 = vec![0usize; 1];
    let mut synth_sentinel_bytes = BTreeSet::new();
    let mut matching_byte_spans = Vec::new();
    let mut cursor_u16 = 0usize;
    let mut any_para_matched = false;

    for (idx, para) in paras.iter().enumerate() {
        let p_resolved = resolve_para_for_mode(cascade, para, MarkupViewMode::NoMarkup);
        let para_ok = filter.matches_paragraph(&p_resolved);
        if para_ok {
            any_para_matched = true;
        }
        if idx > 0 {
            let mut sep_state = SearchWalkState {
                mode: MarkupViewMode::NoMarkup,
                filter: &MarkupFilter::default(),
                searchable: &mut searchable,
                mapped_u16: &mut mapped_u16,
                synth_sentinel_bytes: &mut synth_sentinel_bytes,
                matching_byte_spans: &mut matching_byte_spans,
                cursor_u16: &mut cursor_u16,
                collect_spans: false,
                format_ctx: None,
                para_resolved: None,
            };
            push_char_mapped(&mut sep_state, '\n', false, false);
        }
        let para_fmt = ParaFormatContext {
            cascade,
            filter: para_ok.then_some(filter),
        };
        let mut state = SearchWalkState {
            mode: MarkupViewMode::NoMarkup,
            filter: &MarkupFilter::default(),
            searchable: &mut searchable,
            mapped_u16: &mut mapped_u16,
            synth_sentinel_bytes: &mut synth_sentinel_bytes,
            matching_byte_spans: &mut matching_byte_spans,
            cursor_u16: &mut cursor_u16,
            collect_spans: para_ok,
            format_ctx: para_ok.then_some(&para_fmt),
            para_resolved: para_ok.then_some(&p_resolved),
        };
        let base_run_ok = para_ok
            && (!filter.has_run_criteria()
                || filter.matches_run(&p_resolved.default_run_style, None));
        walk_searchable_inline(&para.children, 0, false, false, base_run_ok, &mut state);
    }

    VisibleParagraphMap {
        projected_full: summary_text.to_owned(),
        searchable,
        orig_byte_to_proj_u16: mapped_u16,
        has_vanish_or_synth: !synth_sentinel_bytes.is_empty(),
        synth_sentinel_bytes,
        matching_byte_spans,
        has_run_filter: true,
        para_matches: any_para_matched,
    }
}

fn plain_visible_map(text: &str) -> VisibleParagraphMap {
    let orig_byte_to_proj_u16 = compute_utf16_prefix_map(text);
    VisibleParagraphMap {
        projected_full: text.to_owned(),
        searchable: text.to_owned(),
        orig_byte_to_proj_u16,
        has_vanish_or_synth: false,
        synth_sentinel_bytes: BTreeSet::new(),
        matching_byte_spans: Vec::new(),
        has_run_filter: false,
        para_matches: true,
    }
}

struct CommentMatchTarget<'a> {
    part_id: &'a PartId,
    paragraph_id: NodeId,
    comment_id: &'a str,
    comment_author: &'a str,
    ctx: &'a CommentScanContext<'a>,
}

fn scan_map_matches(
    target: &CommentMatchTarget<'_>,
    map: &VisibleParagraphMap,
    limit: usize,
    total_steps: &mut usize,
    out: &mut Vec<InternalMatch>,
) -> Result<bool, CommandError> {
    if !map.para_matches {
        return Ok(false);
    }
    let meta = MatchOutputMeta {
        story: &StoryScope::Body,
        part_id: target.part_id,
        paragraph_id: target.paragraph_id,
        comment_id: Some(target.comment_id),
        comment_author: Some(target.comment_author),
        replacement_template: target.ctx.replacement_template,
        match_mode: target.ctx.match_mode,
        whole_word: target.ctx.whole_word,
    };
    scan_with_matcher(
        &meta,
        map,
        target.ctx.matcher,
        target.ctx.format_filter,
        limit,
        total_steps,
        out,
    )
}

fn plan_match_in_part(
    part: &OoxmlPart,
    m: &FindMatch,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
    replacement: &str,
    replace_format: Option<&ReplaceFormatSpec>,
) -> Option<ReplacePlan> {
    let para = find_element_in_part(part, m.paragraph_id)?;
    let has_replace_fmt = replace_format.is_some_and(|f| !f.is_empty());
    let is_format_only = replacement.is_empty() && has_replace_fmt;
    let map = ParagraphOffsetMap::build_in_part(part, para, mode, filter);
    let final_ranges = map.proj_to_final_ranges(m.start_utf16, m.end_utf16);
    if let Some(&(first_start, _)) = final_ranges.first() {
        return Some(ReplacePlan {
            story: m.story.clone(),
            part_id: m.part_id.clone(),
            paragraph_id: m.paragraph_id,
            final_ranges,
            insert_offset: first_start,
            expanded_replacement: String::new(),
            is_format_only,
        });
    }
    if m.start_utf16 == m.end_utf16 {
        let block_ctx = block_del_context_in_part(part, m.paragraph_id, mode, filter);
        if !block_ctx.visible || block_ctx.allow_del_text {
            return None;
        }
        let has_para_fmt = replace_format.is_some_and(ReplaceFormatSpec::has_para_overrides);
        if is_format_only && has_para_fmt {
            return Some(ReplacePlan {
                story: m.story.clone(),
                part_id: m.part_id.clone(),
                paragraph_id: m.paragraph_id,
                final_ranges: Vec::new(),
                insert_offset: 0,
                expanded_replacement: String::new(),
                is_format_only: true,
            });
        }
        if !replacement.is_empty() {
            return Some(ReplacePlan {
                story: m.story.clone(),
                part_id: m.part_id.clone(),
                paragraph_id: m.paragraph_id,
                final_ranges: Vec::new(),
                insert_offset: map.proj_to_final_insert(m.start_utf16),
                expanded_replacement: String::new(),
                is_format_only: false,
            });
        }
    }
    None
}

fn build_replace_batches(
    session: &EditorSession,
    matches: Vec<InternalMatch>,
    replacement_template: &str,
    replace_format: Option<&ReplaceFormatSpec>,
) -> Result<ReplaceBatches, CommandError> {
    let mode = session.markup_mode();
    let filter = session.markup_filter();
    let mut story_plans = Vec::new();
    let mut comment_order = Vec::new();
    let mut comment_map: BTreeMap<String, Vec<CommentSpanEdit>> = BTreeMap::new();

    for m in matches {
        if let Some(ref cid) = m.hit.comment_id {
            if replacement_template.is_empty() && replace_format.is_some_and(|f| !f.is_empty()) {
                continue;
            }
            validate_comment_text_bounds(&m.expanded_replacement)?;
            let entry = comment_map.entry(cid.clone()).or_insert_with(|| {
                comment_order.push(cid.clone());
                Vec::new()
            });
            entry.push(CommentSpanEdit {
                start_utf16: m.hit.start_utf16,
                end_utf16: m.hit.end_utf16,
                replacement: m.expanded_replacement,
            });
        } else if let Some(part) = session.package().part(&m.hit.part_id)
            && let Some(mut plan) = plan_match_in_part(
                part,
                &m.hit,
                mode,
                filter,
                replacement_template,
                replace_format,
            )
        {
            if !plan.is_format_only {
                validate_story_replacement_text(&m.expanded_replacement)?;
            }
            plan.expanded_replacement = m.expanded_replacement;
            story_plans.push(plan);
        }
    }

    let comment_batches = comment_order
        .into_iter()
        .filter_map(|cid| {
            comment_map.remove(&cid).map(|edits| CommentReplaceBatch {
                comment_id: cid,
                edits,
            })
        })
        .collect();
    Ok(ReplaceBatches {
        story_plans,
        comment_batches,
    })
}

fn prepare_comment_updates(
    pkg: &OoxmlPackage,
    batches: &[CommentReplaceBatch],
) -> Result<Vec<(String, String)>, CommandError> {
    if batches.is_empty() {
        return Ok(Vec::new());
    }
    let comments = list_comments(pkg);
    let text_by_id: BTreeMap<String, String> =
        comments.into_iter().map(|c| (c.id, c.text)).collect();
    let mut updates = Vec::with_capacity(batches.len());
    for batch in batches {
        let orig = text_by_id
            .get(&batch.comment_id)
            .ok_or(CommandError::Rejected(StoreRejection::NodeNotFound))?;
        let updated = apply_comment_edits_to_text(orig, &batch.edits)?;
        validate_comment_text_bounds(&updated)?;
        updates.push((batch.comment_id.clone(), updated));
    }
    Ok(updates)
}

fn apply_comment_edits_to_text(
    orig: &str,
    edits: &[CommentSpanEdit],
) -> Result<String, CommandError> {
    let u16_to_byte = compute_utf16_to_byte_map(orig);
    let mut ordered = edits.to_vec();
    ordered.sort_by_key(|e| (e.start_utf16, e.end_utf16));
    let mut updated = orig.to_owned();
    for edit in ordered.iter().rev() {
        let bs = u16_to_byte
            .get(edit.start_utf16)
            .copied()
            .ok_or_else(|| CommandError::BadRequest("comment match start out of range".into()))?;
        let be = u16_to_byte
            .get(edit.end_utf16)
            .copied()
            .ok_or_else(|| CommandError::BadRequest("comment match end out of range".into()))?;
        updated.replace_range(bs..be, &edit.replacement);
    }
    Ok(updated)
}

fn compute_utf16_to_byte_map(text: &str) -> Vec<usize> {
    let total_u16 = text.encode_utf16().count();
    let mut map = Vec::with_capacity(total_u16 + 1);
    for (byte_idx, ch) in text.char_indices() {
        for _ in 0..ch.len_utf16() {
            map.push(byte_idx);
        }
    }
    map.push(text.len());
    map
}

fn execute_single_comment_replace(
    session: &mut EditorSession,
    matched: &InternalMatch,
) -> Result<Option<FindMatch>, CommandError> {
    let Some(ref cid) = matched.hit.comment_id else {
        return Ok(None);
    };
    let batch = [CommentReplaceBatch {
        comment_id: cid.clone(),
        edits: vec![CommentSpanEdit {
            start_utf16: matched.hit.start_utf16,
            end_utf16: matched.hit.end_utf16,
            replacement: matched.expanded_replacement.clone(),
        }],
    }];
    let updates = prepare_comment_updates(session.package(), &batch)?;
    let story = session.selection().story().clone();
    let selection_before = Some(session.final_selection_mark());
    session.with_atomic_package_undo(story, selection_before, |store| {
        execute_comment_updates(store, &updates)?;
        Ok(((), selection_before))
    })?;
    session.set_active_comment_id(Some(cid.clone()));
    Ok(Some(matched.hit.clone()))
}

fn execute_single_story_replace(
    session: &mut EditorSession,
    matched: &InternalMatch,
    replacement_template: &str,
    options: &FindOptions,
) -> Result<Option<FindMatch>, CommandError> {
    let mode = session.markup_mode();
    let filter = session.markup_filter().clone();
    let Some(part) = session.package().part(&matched.hit.part_id) else {
        return Ok(None);
    };
    let Some(mut plan) = plan_match_in_part(
        part,
        &matched.hit,
        mode,
        &filter,
        replacement_template,
        options.replace_format.as_ref(),
    ) else {
        return Ok(None);
    };
    if !plan.is_format_only {
        validate_story_replacement_text(&matched.expanded_replacement)?;
    }
    plan.expanded_replacement = matched.expanded_replacement.clone();

    let next_final = if plan.is_format_only {
        plan.final_ranges
            .last()
            .map_or(plan.insert_offset, |&(_, fe)| fe)
    } else {
        plan.insert_offset
            .saturating_add(plan.expanded_replacement.encode_utf16().count())
    };
    let post_mark = SelectionMark {
        paragraph_id: matched.hit.paragraph_id,
        start: next_final,
        end: next_final,
    };
    let cascade = options
        .replace_format
        .as_ref()
        .filter(|f| f.has_run_overrides())
        .map(|_| session.style_cascade());
    let tracked = session.tracked_authoring_config_opt();
    let selection_before = Some(session.final_selection_mark());
    let story = matched.hit.story.clone();
    session.with_atomic_package_undo(story.clone(), selection_before, |store| {
        execute_story_replace_plans(
            store,
            &[plan],
            options.replace_format.as_ref(),
            cascade.as_deref(),
            tracked.as_ref(),
        )?;
        Ok(((), Some(post_mark)))
    })?;

    let next_caret =
        session.final_to_projected_offset(&matched.hit.story, matched.hit.paragraph_id, next_final);
    let _ = session.set_selection(DocumentSelection::collapsed(
        matched.hit.story.clone(),
        CaretPosition {
            part_id: matched.hit.part_id.clone(),
            paragraph_id: matched.hit.paragraph_id,
            utf16_offset: next_caret,
        },
    ));
    session.set_active_comment_id(None);
    Ok(Some(matched.hit.clone()))
}

fn commit_replace_all_atomically(
    session: &mut EditorSession,
    story_plans: &[ReplacePlan],
    comment_updates: &[(String, String)],
    replace_format: Option<&ReplaceFormatSpec>,
) -> Result<(), CommandError> {
    let tracked = session.tracked_authoring_config_opt();
    let cascade = replace_format
        .filter(|f| f.has_run_overrides())
        .map(|_| session.style_cascade());
    let sel_story = session.selection().story().clone();
    let anchor = session.selection().anchor();
    let anchor_final = session.projected_to_final_caret(
        &sel_story,
        anchor.paragraph_id,
        usize::try_from(anchor.utf16_offset).unwrap_or(0),
    );
    let selection_before = Some(session.final_selection_mark());
    session.with_atomic_package_undo(sel_story.clone(), selection_before, |store| {
        if !story_plans.is_empty() {
            execute_story_replace_plans(
                store,
                story_plans,
                replace_format,
                cascade.as_deref(),
                tracked.as_ref(),
            )?;
        }
        if !comment_updates.is_empty() {
            execute_comment_updates(store, comment_updates)?;
        }
        let anchor_mark =
            clamp_final_mark_in_store(store, &sel_story, anchor.paragraph_id, anchor_final);
        Ok(((), anchor_mark))
    })?;
    let story_now = session.selection().story().clone();
    let anchor_now = session.selection().anchor();
    let _ = session.set_selection(DocumentSelection::collapsed(story_now, anchor_now));
    Ok(())
}

fn execute_comment_updates(
    store: &mut TreePackageStore,
    updates: &[(String, String)],
) -> Result<(), CommandError> {
    for (comment_id, text) in updates {
        store.transact_story(
            StoryScope::Body,
            [TreeDocOp::EditCommentText {
                comment_id: comment_id.clone(),
                text: text.clone(),
            }],
            TransactionOptions::interactive(),
        )?;
    }
    Ok(())
}

fn execute_story_replace_plans(
    store: &mut TreePackageStore,
    plans: &[ReplacePlan],
    replace_format: Option<&ReplaceFormatSpec>,
    cascade: Option<&StyleCascade>,
    tracked: Option<&rocx_review::TrackedAuthoringConfig>,
) -> Result<(), CommandError> {
    if let Some(fmt) = replace_format
        && fmt.has_para_overrides()
    {
        apply_paragraph_replace_format_to_plans(store, plans, fmt, tracked)?;
    }
    for plan in plans.iter().rev() {
        execute_single_plan_ops(store, plan, replace_format, cascade, tracked)?;
    }
    Ok(())
}

struct RunFormatSnapshot {
    d8_and_additive: Vec<OoxmlProperty>,
    opentype: OpenTypeFeatureSettings,
    variations: Vec<FontVariationCoord>,
}

fn run_rpr_element(run_elem: &OoxmlElement) -> Option<&OoxmlElement> {
    run_elem.children.iter().find_map(|c| {
        c.as_element()
            .filter(|e| e.is_wml("rPr"))
            .map(AsRef::as_ref)
    })
}

fn snapshot_run_format_at_offset(
    store: &TreePackageStore,
    part_id: &PartId,
    paragraph_id: NodeId,
    offset: usize,
) -> Option<RunFormatSnapshot> {
    let part = store.package().part(part_id)?;
    let para = find_element_in_part(part, paragraph_id)?;
    let (_, _, run_elem) = run_slices_in_range(para, offset, offset + 1)
        .into_iter()
        .next()?;
    let rpr = run_rpr_element(run_elem);
    let mut props = extract_run_elem_d8_props(run_elem);
    if let Some(rpr_el) = rpr {
        for additive in ADDITIVE_RUN_PROPERTIES {
            if let Some(prop_el) = rpr_el
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml(additive))
            {
                props.push(OoxmlProperty::with_attrs(
                    prop_el.local_name.as_ref(),
                    prop_el
                        .attributes
                        .iter()
                        .map(|a| (a.local_name.as_ref(), a.value.as_ref())),
                ));
            }
        }
    }
    let opentype = rpr.map_or_else(OpenTypeFeatureSettings::default, read_rpr_opentype);
    let variations = rpr.map_or_else(Vec::new, read_rpr_variations);
    Some(RunFormatSnapshot {
        d8_and_additive: props,
        opentype,
        variations,
    })
}

fn inserted_range_has_d8_or_typography(
    store: &TreePackageStore,
    part_id: &PartId,
    paragraph_id: NodeId,
    start: usize,
    end: usize,
) -> (bool, bool) {
    let Some(part) = store.package().part(part_id) else {
        return (false, false);
    };
    let Some(para) = find_element_in_part(part, paragraph_id) else {
        return (false, false);
    };
    let slices = run_slices_in_range(para, start, end);
    let has_d8 = slices
        .iter()
        .any(|(_, _, r)| !extract_run_elem_d8_props(r).is_empty());
    let has_typo = slices.iter().any(|(_, _, r)| {
        run_rpr_element(r).is_some_and(|rpr| {
            !read_rpr_opentype(rpr).is_default() || !read_rpr_variations(rpr).is_empty()
        })
    });
    (has_d8, has_typo)
}

fn restore_run_format_snapshot(
    store: &mut TreePackageStore,
    plan: &ReplacePlan,
    repl_u16: usize,
    snap: RunFormatSnapshot,
    tracked: Option<&rocx_review::TrackedAuthoringConfig>,
) -> Result<(), CommandError> {
    let repl_end = plan.insert_offset + repl_u16;
    let (curr_has_d8, curr_has_typo) = inserted_range_has_d8_or_typography(
        store,
        &plan.part_id,
        plan.paragraph_id,
        plan.insert_offset,
        repl_end,
    );
    if !snap.d8_and_additive.is_empty() || curr_has_d8 {
        if let Some(cfg) = tracked {
            TrackedAuthoringEngine::set_run_properties(
                store,
                &plan.part_id,
                plan.paragraph_id,
                plan.insert_offset,
                repl_end,
                snap.d8_and_additive,
                cfg,
            )?;
        } else {
            store.transact_story(
                plan.story.clone(),
                [TreeDocOp::SetRunProperties {
                    paragraph_id: plan.paragraph_id,
                    start: plan.insert_offset,
                    end: repl_end,
                    properties: snap.d8_and_additive,
                }],
                TransactionOptions::interactive(),
            )?;
        }
    }
    if tracked.is_none()
        && (!snap.opentype.is_default() || !snap.variations.is_empty() || curr_has_typo)
    {
        store.transact_story(
            plan.story.clone(),
            [TreeDocOp::SetRunTypography {
                paragraph_id: plan.paragraph_id,
                start: plan.insert_offset,
                end: repl_end,
                opentype: Some(snap.opentype),
                variations: Some(snap.variations),
                char_scale_pct: None,
                kerning_min_half_pt: None,
            }],
            TransactionOptions::interactive(),
        )?;
    }
    Ok(())
}

fn execute_single_plan_ops(
    store: &mut TreePackageStore,
    plan: &ReplacePlan,
    replace_format: Option<&ReplaceFormatSpec>,
    cascade: Option<&StyleCascade>,
    tracked: Option<&rocx_review::TrackedAuthoringConfig>,
) -> Result<(), CommandError> {
    if plan.is_format_only {
        if let Some(fmt) = replace_format
            && fmt.has_run_overrides()
            && let Some(cas) = cascade
        {
            for &(fs, fe) in plan.final_ranges.iter().rev() {
                if fs < fe {
                    apply_run_replace_format(
                        store,
                        &RunReplaceTarget {
                            story: &plan.story,
                            part_id: &plan.part_id,
                            paragraph_id: plan.paragraph_id,
                            start: fs,
                            end: fe,
                        },
                        cas,
                        fmt,
                        tracked,
                    )?;
                }
            }
        }
        return Ok(());
    }

    let base_format_snapshot = if !plan.expanded_replacement.is_empty() {
        plan.final_ranges
            .iter()
            .copied()
            .find(|&(fs, fe)| fs < fe)
            .and_then(|(fs, _)| {
                snapshot_run_format_at_offset(store, &plan.part_id, plan.paragraph_id, fs)
            })
    } else {
        None
    };

    for &(fs, fe) in plan.final_ranges.iter().rev() {
        if fs < fe {
            delete_story_range(store, plan, fs, fe, tracked)?;
        }
    }
    if !plan.expanded_replacement.is_empty() {
        insert_story_text(store, plan, tracked)?;
        let repl_u16 = plan.expanded_replacement.encode_utf16().count();
        if repl_u16 > 0 {
            if let Some(snap) = base_format_snapshot {
                restore_run_format_snapshot(store, plan, repl_u16, snap, tracked)?;
            }
            if let Some(fmt) = replace_format
                && fmt.has_run_overrides()
                && let Some(cas) = cascade
            {
                apply_run_replace_format(
                    store,
                    &RunReplaceTarget {
                        story: &plan.story,
                        part_id: &plan.part_id,
                        paragraph_id: plan.paragraph_id,
                        start: plan.insert_offset,
                        end: plan.insert_offset + repl_u16,
                    },
                    cas,
                    fmt,
                    tracked,
                )?;
            }
        }
    }
    Ok(())
}

fn delete_story_range(
    store: &mut TreePackageStore,
    plan: &ReplacePlan,
    fs: usize,
    fe: usize,
    tracked: Option<&rocx_review::TrackedAuthoringConfig>,
) -> Result<(), CommandError> {
    if let Some(cfg) = tracked {
        TrackedAuthoringEngine::delete_range(store, &plan.part_id, plan.paragraph_id, fs, fe, cfg)?;
    } else {
        store.transact_story(
            plan.story.clone(),
            [TreeDocOp::DeleteText {
                paragraph_id: plan.paragraph_id,
                start: fs,
                end: fe,
            }],
            TransactionOptions::interactive(),
        )?;
    }
    Ok(())
}

fn insert_story_text(
    store: &mut TreePackageStore,
    plan: &ReplacePlan,
    tracked: Option<&rocx_review::TrackedAuthoringConfig>,
) -> Result<(), CommandError> {
    if let Some(cfg) = tracked {
        TrackedAuthoringEngine::insert_text(
            store,
            &plan.part_id,
            plan.paragraph_id,
            plan.insert_offset,
            &plan.expanded_replacement,
            cfg,
        )?;
    } else {
        store.transact_story(
            plan.story.clone(),
            [TreeDocOp::InsertText {
                paragraph_id: plan.paragraph_id,
                offset: plan.insert_offset,
                text: plan.expanded_replacement.clone(),
            }],
            TransactionOptions::interactive(),
        )?;
    }
    Ok(())
}

fn apply_paragraph_replace_format_to_plans(
    store: &mut TreePackageStore,
    plans: &[ReplacePlan],
    fmt: &ReplaceFormatSpec,
    tracked: Option<&rocx_review::TrackedAuthoringConfig>,
) -> Result<(), CommandError> {
    let mut seen = BTreeSet::new();
    for plan in plans {
        if !seen.insert((plan.part_id.clone(), plan.paragraph_id)) {
            continue;
        }
        let Some(part) = store.package().part(&plan.part_id) else {
            continue;
        };
        let Some(para) = find_element_in_part(part, plan.paragraph_id) else {
            continue;
        };
        let mut props = extract_paragraph_d8(para);
        if let Some(ref p_style) = fmt.para_style_id {
            remove_props(&mut props, &["pStyle"]);
            props.push(OoxmlProperty::val("pStyle", p_style.as_str()));
        }
        if let Some(ref align) = fmt.alignment {
            let jc = canonical_alignment_wml(align)?;
            remove_props(&mut props, &["jc"]);
            props.push(OoxmlProperty::val("jc", jc));
        }
        if let Some(cfg) = tracked {
            TrackedAuthoringEngine::set_paragraph_properties(
                store,
                &plan.part_id,
                plan.paragraph_id,
                props,
                cfg,
            )?;
        } else {
            store.transact_story(
                plan.story.clone(),
                [TreeDocOp::SetParagraphProperties {
                    paragraph_id: plan.paragraph_id,
                    properties: props,
                    suppress_line_numbers: None,
                    suppress_auto_hyphens: None,
                }],
                TransactionOptions::interactive(),
            )?;
        }
    }
    Ok(())
}

struct RunReplaceTarget<'a> {
    story: &'a StoryScope,
    part_id: &'a PartId,
    paragraph_id: NodeId,
    start: usize,
    end: usize,
}

fn apply_run_replace_format(
    store: &mut TreePackageStore,
    target: &RunReplaceTarget<'_>,
    cascade: &StyleCascade,
    fmt: &ReplaceFormatSpec,
    tracked: Option<&rocx_review::TrackedAuthoringConfig>,
) -> Result<(), CommandError> {
    let writes: Vec<(usize, usize, Vec<OoxmlProperty>)> = {
        let Some(part) = store.package().part(target.part_id) else {
            return Ok(());
        };
        let Some(para) = find_element_in_part(part, target.paragraph_id) else {
            return Ok(());
        };
        let p_resolved = resolve_para_with_cascade(cascade, para);
        let slices = run_slices_in_range(para, target.start, target.end);
        let mut out = Vec::with_capacity(slices.len().max(1));
        if slices.is_empty() {
            let mut props = Vec::new();
            apply_replace_format_on_props(
                &mut props,
                p_resolved.mark_run_style(),
                cascade,
                &p_resolved,
                fmt,
            )?;
            out.push((target.start, target.end, props));
        } else {
            for (cs, ce, run_elem) in slices {
                let mut props = extract_run_elem_d8_props(run_elem);
                let base_r_style = run_r_style_id(run_elem);
                let inherited =
                    cascade.resolve_run(&p_resolved.default_run_style, base_r_style, None);
                apply_replace_format_on_props(&mut props, &inherited, cascade, &p_resolved, fmt)?;
                out.push((cs, ce, props));
            }
        }
        out
    };
    for (cs, ce, props) in writes {
        if cs >= ce {
            continue;
        }
        if let Some(cfg) = tracked {
            TrackedAuthoringEngine::set_run_properties(
                store,
                target.part_id,
                target.paragraph_id,
                cs,
                ce,
                props,
                cfg,
            )?;
        } else {
            store.transact_story(
                target.story.clone(),
                [TreeDocOp::SetRunProperties {
                    paragraph_id: target.paragraph_id,
                    start: cs,
                    end: ce,
                    properties: props,
                }],
                TransactionOptions::interactive(),
            )?;
        }
    }
    Ok(())
}

fn apply_replace_format_on_props(
    props: &mut Vec<OoxmlProperty>,
    base_inherited: &ResolvedRunStyle,
    cascade: &StyleCascade,
    p_resolved: &ResolvedParagraphStyle,
    fmt: &ReplaceFormatSpec,
) -> Result<(), CommandError> {
    let eff_inherited;
    let inherited = if let Some(ref c_style) = fmt.char_style_id {
        remove_props(props, &["rStyle"]);
        props.push(OoxmlProperty::val("rStyle", c_style.as_str()));
        eff_inherited =
            cascade.resolve_run(&p_resolved.default_run_style, Some(c_style.as_str()), None);
        &eff_inherited
    } else {
        base_inherited
    };
    if let Some(bold) = fmt.bold {
        remove_props(props, &["bCs"]);
        set_toggle_run_prop(props, "b", bold, inherited.is_bold());
    }
    if let Some(italic) = fmt.italic {
        remove_props(props, &["iCs"]);
        set_toggle_run_prop(props, "i", italic, inherited.is_italic());
    }
    if let Some(underline) = fmt.underline {
        let desired = if underline { "single" } else { "none" };
        remove_props(props, &["u"]);
        if underline || inherited.underline != UnderlineStyle::None {
            props.push(OoxmlProperty::val("u", desired));
        }
    }
    if let Some(strike) = fmt.strike {
        set_toggle_run_prop(props, "strike", strike, inherited.is_strike());
    }
    apply_replace_format_value_props(props, fmt)
}

fn apply_replace_format_value_props(
    props: &mut Vec<OoxmlProperty>,
    fmt: &ReplaceFormatSpec,
) -> Result<(), CommandError> {
    if let Some(ref fam) = fmt.font_family {
        let trimmed = fam.trim();
        remove_props(props, &["rFonts"]);
        props.push(OoxmlProperty::with_attrs(
            "rFonts",
            [
                ("ascii", trimmed),
                ("hAnsi", trimmed),
                ("cs", trimmed),
                ("eastAsia", trimmed),
            ],
        ));
    }
    if let Some(pt) = fmt.font_size_pt {
        let hp = ((pt * 2.0).round() as u32).to_string();
        remove_props(props, &["sz", "szCs"]);
        props.push(OoxmlProperty::val("sz", hp.as_str()));
        props.push(OoxmlProperty::val("szCs", hp.as_str()));
    }
    if let Some(ref color) = fmt.color_hex {
        let norm = normalize_color_hex_or_auto(color)?;
        remove_props(props, &["color"]);
        props.push(OoxmlProperty::val("color", norm.as_str()));
    }
    if let Some(ref hl) = fmt.highlight {
        let token = validate_highlight_token(hl)?;
        remove_props(props, &["highlight"]);
        if token != "none" {
            props.push(OoxmlProperty::val("highlight", token));
        }
    }
    Ok(())
}

fn set_toggle_run_prop(props: &mut Vec<OoxmlProperty>, name: &str, desired: bool, inherited: bool) {
    remove_props(props, &[name]);
    if desired {
        props.push(OoxmlProperty::flag(name));
    } else if inherited {
        props.push(OoxmlProperty::val(name, "0"));
    }
}

fn clamp_final_mark_in_store(
    store: &TreePackageStore,
    story: &StoryScope,
    paragraph_id: NodeId,
    final_off: usize,
) -> Option<SelectionMark> {
    let story_store = store.open_story(story)?;
    let part = store.package().part(story_store.target_part_id())?;
    let para = find_element_in_part(part, paragraph_id)?;
    let len = project_paragraph_text_in_part(
        part,
        para,
        MarkupViewMode::NoMarkup,
        &MarkupFilter::default(),
    )
    .encode_utf16()
    .count();
    let clamped = final_off.min(len);
    Some(SelectionMark {
        paragraph_id,
        start: clamped,
        end: clamped,
    })
}

fn is_comment_replaceable(replacement_template: &str, options: &FindOptions) -> bool {
    !(replacement_template.is_empty()
        && options
            .replace_format
            .as_ref()
            .is_some_and(|f| !f.is_empty()))
}

fn find_active_comment_match(
    session: &EditorSession,
    pattern: &str,
    replacement_template: &str,
    options: &FindOptions,
) -> Result<Option<InternalMatch>, CommandError> {
    let Some(active_cid) = session.active_comment_id() else {
        return Ok(None);
    };
    if !is_comment_replaceable(replacement_template, options) {
        return Ok(None);
    }
    let (all, _) = find_all_internal(session, pattern, Some(replacement_template), options)?;
    Ok(all
        .into_iter()
        .find(|m| m.hit.comment_id.as_deref() == Some(active_cid)))
}

fn find_selected_or_next_match(
    session: &EditorSession,
    pattern: &str,
    replacement_template: &str,
    options: &FindOptions,
) -> Result<Option<InternalMatch>, CommandError> {
    if matches!(
        options.scope,
        FindScope::Comments | FindScope::DocumentAndComments
    ) && let Some(hit) =
        find_active_comment_match(session, pattern, replacement_template, options)?
    {
        return Ok(Some(hit));
    }
    if options.scope == FindScope::Comments {
        return find_next_replaceable(session, pattern, replacement_template, options);
    }

    let sel_story = session.selection().story().clone();
    let active_matches_scope = match options.scope {
        FindScope::ActiveStory => {
            let target_story = options.story.as_ref().unwrap_or(&sel_story);
            target_story == &sel_story
        }
        FindScope::AllStories | FindScope::DocumentAndComments => true,
        FindScope::Comments => false,
    };

    if active_matches_scope
        && !session.selection().is_caret_collapsed()
        && let Some(exact) =
            try_match_selected_span(session, &sel_story, pattern, replacement_template, options)?
    {
        return Ok(Some(exact));
    }
    find_next_replaceable(session, pattern, replacement_template, options)
}

fn try_match_selected_span(
    session: &EditorSession,
    sel_story: &StoryScope,
    pattern: &str,
    replacement_template: &str,
    options: &FindOptions,
) -> Result<Option<InternalMatch>, CommandError> {
    let ordered = session.ordered_selection();
    if ordered.start.paragraph_id != ordered.end.paragraph_id {
        return Ok(None);
    }
    let s = usize::try_from(ordered.start.utf16_offset).unwrap_or(0);
    let e = usize::try_from(ordered.end.utf16_offset).unwrap_or(0);
    let mode = session.markup_mode();
    let filter = session.markup_filter();
    let Some((part_id, part)) = story_part_and_id(session.package(), sel_story) else {
        return Ok(None);
    };
    let Some(para) = find_element_in_part(part, ordered.start.paragraph_id) else {
        return Ok(None);
    };
    let block_ctx = block_del_context_in_part(part, ordered.start.paragraph_id, mode, filter);
    if !block_ctx.visible {
        return Ok(None);
    }

    let matcher = SearchMatcher::compile(pattern, options)?;
    let cascade_opt = options
        .find_format
        .as_ref()
        .filter(|f| !f.is_empty())
        .map(|_| session.style_cascade());
    let format_filter = options.find_format.as_ref().filter(|f| !f.is_empty());
    let ctx = SearchProjContext {
        story: sel_story,
        part_id: &part_id,
        mode,
        filter,
        format_ctx: cascade_opt.as_ref().map(|c| ParaFormatContext {
            cascade: c,
            filter: format_filter,
        }),
        replacement_template: Some(replacement_template),
        match_mode: options.match_mode,
        whole_word: options.whole_word,
    };
    let mut hits = Vec::new();
    let mut steps = 0usize;
    let _ = scan_paragraph_matches(
        &ctx,
        para,
        block_ctx.allow_del_text,
        &matcher,
        1024,
        &mut steps,
        &mut hits,
    )?;
    Ok(hits.into_iter().find(|m| {
        m.hit.start_utf16 == s
            && m.hit.end_utf16 == e
            && plan_match_in_part(
                part,
                &m.hit,
                mode,
                filter,
                replacement_template,
                options.replace_format.as_ref(),
            )
            .is_some()
    }))
}

fn find_next_replaceable(
    session: &EditorSession,
    pattern: &str,
    replacement_template: &str,
    options: &FindOptions,
) -> Result<Option<InternalMatch>, CommandError> {
    let (matches, _) = find_all_internal(session, pattern, Some(replacement_template), options)?;
    let mode = session.markup_mode();
    let filter = session.markup_filter();
    let is_replaceable = |m: &InternalMatch| {
        if m.hit.comment_id.is_some() {
            return is_comment_replaceable(replacement_template, options);
        }
        session
            .package()
            .part(&m.hit.part_id)
            .and_then(|part| {
                plan_match_in_part(
                    part,
                    &m.hit,
                    mode,
                    filter,
                    replacement_template,
                    options.replace_format.as_ref(),
                )
            })
            .is_some()
    };
    Ok(pick_next_match(session, options, matches, is_replaceable))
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

fn pick_next_match<T, F>(
    session: &EditorSession,
    options: &FindOptions,
    matches: Vec<T>,
    mut is_eligible: F,
) -> Option<T>
where
    T: HasFindMatch,
    F: FnMut(&T) -> bool,
{
    if matches.is_empty() {
        return None;
    }
    if options.scope == FindScope::Comments
        || (options.scope == FindScope::DocumentAndComments
            && session.active_comment_id().is_some())
    {
        return pick_next_comment_match(session, options.wrap, matches, is_eligible);
    }
    let Ok(story_targets) = collect_story_targets(session, options) else {
        return matches.into_iter().find(|m| is_eligible(m));
    };
    let sel_story = session.selection().story();
    let Some(cursor_story_idx) = story_targets.iter().position(|(s, _)| s == sel_story) else {
        return matches.into_iter().find(|m| is_eligible(m));
    };
    let Some(cursor_part) = session.package().part(&story_targets[cursor_story_idx].1) else {
        return matches.into_iter().find(|m| is_eligible(m));
    };

    let mut para_entries = Vec::new();
    collect_visible_story_paragraphs_for_mode(
        &cursor_part.root,
        0,
        BlockDelContext::default(),
        session.markup_mode(),
        session.markup_filter(),
        &mut para_entries,
    );
    let ordered = session.ordered_selection();
    let cursor_pos = if session.selection().is_caret_collapsed() {
        &ordered.start
    } else {
        &ordered.end
    };
    let cursor_ord = para_entries
        .iter()
        .position(|&(id, _)| id == cursor_pos.paragraph_id)
        .unwrap_or(0);
    let cursor_utf16 = usize::try_from(cursor_pos.utf16_offset).unwrap_or(0);
    let comment_story_idx = story_targets.len();

    let after_idx = matches.iter().position(|item| {
        let m = item.find_match();
        let m_story_idx = if m.comment_id.is_some() {
            comment_story_idx
        } else {
            story_targets
                .iter()
                .position(|(_, pid)| pid == &m.part_id)
                .unwrap_or(comment_story_idx)
        };
        let is_after = if m_story_idx > cursor_story_idx {
            true
        } else if m_story_idx < cursor_story_idx {
            false
        } else {
            let m_ord = para_entries
                .iter()
                .position(|&(id, _)| id == m.paragraph_id)
                .unwrap_or(0);
            m_ord > cursor_ord || (m_ord == cursor_ord && m.start_utf16 >= cursor_utf16)
        };
        is_after && is_eligible(item)
    });

    if let Some(idx) = after_idx {
        return matches.into_iter().nth(idx);
    }
    if options.wrap {
        return matches.into_iter().find(|m| is_eligible(m));
    }
    None
}

fn pick_next_comment_match<T, F>(
    session: &EditorSession,
    wrap: bool,
    matches: Vec<T>,
    mut is_eligible: F,
) -> Option<T>
where
    T: HasFindMatch,
    F: FnMut(&T) -> bool,
{
    let Some(active_cid) = session.active_comment_id() else {
        return matches.into_iter().find(|m| is_eligible(m));
    };
    let comment_ids: Vec<String> = list_comments(session.package())
        .into_iter()
        .map(|c| c.id)
        .collect();
    let Some(active_idx) = comment_ids.iter().position(|id| id == active_cid) else {
        return matches.into_iter().find(|m| is_eligible(m));
    };
    let after_idx = matches.iter().position(|item| {
        let Some(ref cid) = item.find_match().comment_id else {
            return false;
        };
        let m_idx = comment_ids.iter().position(|id| id == cid).unwrap_or(0);
        m_idx > active_idx && is_eligible(item)
    });
    if let Some(idx) = after_idx {
        return matches.into_iter().nth(idx);
    }
    if wrap {
        return matches.into_iter().find(|m| is_eligible(m));
    }
    None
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

fn elem_is_ins_like(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::RevisionInsert | NodeKind::RevisionMoveTo
    ) || (elem.kind == NodeKind::Generic
        && elem.namespace == XmlNamespace::Wml
        && matches!(elem.local_name.as_ref(), "ins" | "moveTo"))
}

fn elem_is_del_like(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::RevisionDelete | NodeKind::RevisionMoveFrom
    ) || (elem.kind == NodeKind::Generic
        && elem.namespace == XmlNamespace::Wml
        && matches!(elem.local_name.as_ref(), "del" | "moveFrom"))
}

fn collect_visible_story_paragraphs_for_mode(
    elem: &OoxmlElement,
    depth: usize,
    block_ctx: BlockDelContext,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
    out: &mut Vec<(NodeId, bool)>,
) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    if elem.kind == NodeKind::Paragraph {
        if block_ctx.visible {
            out.push((elem.id, block_ctx.allow_del_text));
        }
        return;
    }
    if matches!(
        elem.kind,
        NodeKind::ParagraphProperties | NodeKind::RunProperties
    ) || elem.is_wml("sectPr")
    {
        return;
    }
    let next_ctx = step_block_del_context(elem, block_ctx, mode, filter);
    if !next_ctx.visible {
        return;
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_visible_story_paragraphs_for_mode(ce, depth + 1, next_ctx, mode, filter, out);
        }
    }
}

fn paragraph_has_any_vanish(para: &OoxmlElement, depth: usize) -> bool {
    if depth > MAX_INLINE_DEPTH || is_search_suppressed_elem(para) || para.is_wml("txbxContent") {
        return false;
    }
    for child in &para.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if (ce.kind == NodeKind::Run || (ce.kind == NodeKind::Generic && ce.is_wml("r")))
            && run_has_vanish(ce)
        {
            return true;
        }
        if paragraph_has_any_vanish(ce, depth + 1) {
            return true;
        }
    }
    false
}

fn resolve_para_for_mode(
    cascade: &StyleCascade,
    para: &OoxmlElement,
    mode: MarkupViewMode,
) -> ResolvedParagraphStyle {
    let ppr = para
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("pPr")));
    let p_style_id = ppr.and_then(|p| {
        p.children
            .iter()
            .find_map(|c| c.as_element().filter(|e| e.is_wml("pStyle")))
            .and_then(|e| e.wml_attr("val"))
    });
    cascade.resolve_paragraph_for_markup_mode(p_style_id, ppr.map(|v| &**v), None, mode)
}

fn rpr_r_style_id(rpr: &OoxmlElement) -> Option<&str> {
    rpr.children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("rStyle")))
        .and_then(|e| e.wml_attr("val"))
}

fn run_r_style_id(run: &OoxmlElement) -> Option<&str> {
    run.children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("rPr")))
        .and_then(|r| rpr_r_style_id(r))
}

fn effective_run_r_style_id(run: &OoxmlElement, mode: MarkupViewMode) -> Option<&str> {
    let rpr = run
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("rPr")))?;
    if mode == MarkupViewMode::Original
        && let Some(change) = rpr
            .children
            .iter()
            .rev()
            .find_map(|c| c.as_element().filter(|e| e.is_wml("rPrChange")))
    {
        return change
            .children
            .iter()
            .find_map(|c| c.as_element().filter(|e| e.is_wml("rPr")))
            .and_then(|inner| rpr_r_style_id(inner));
    }
    rpr_r_style_id(rpr)
}

fn build_searchable_paragraph(
    para: &OoxmlElement,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
    block_allow_del_text: bool,
    format_ctx: Option<&ParaFormatContext<'_>>,
    collect_format_spans: bool,
) -> VisibleParagraphMap {
    let para_resolved = format_ctx.map(|fc| resolve_para_for_mode(fc.cascade, para, mode));
    let para_matches = match (format_ctx.and_then(|fc| fc.filter), para_resolved.as_ref()) {
        (Some(fmt), Some(resolved)) => fmt.matches_paragraph(resolved),
        _ => true,
    };
    if !para_matches {
        return VisibleParagraphMap {
            projected_full: String::new(),
            searchable: String::new(),
            orig_byte_to_proj_u16: Vec::new(),
            has_vanish_or_synth: false,
            synth_sentinel_bytes: BTreeSet::new(),
            matching_byte_spans: Vec::new(),
            has_run_filter: collect_format_spans,
            para_matches: false,
        };
    }

    let projected_full = project_paragraph_text_in_context(
        para,
        mode,
        filter,
        BlockDelContext {
            visible: true,
            allow_del_text: block_allow_del_text,
        },
    );
    let orig_byte_to_proj_u16 = compute_utf16_prefix_map(&projected_full);
    let need_run_spans = collect_format_spans
        && format_ctx
            .and_then(|fc| fc.filter)
            .is_some_and(FindFormatFilter::has_run_criteria);
    let need_walk = need_run_spans || collect_format_spans || paragraph_has_any_vanish(para, 0);
    if !need_walk {
        return VisibleParagraphMap {
            searchable: projected_full.clone(),
            projected_full,
            orig_byte_to_proj_u16,
            has_vanish_or_synth: false,
            synth_sentinel_bytes: BTreeSet::new(),
            matching_byte_spans: Vec::new(),
            has_run_filter: false,
            para_matches: true,
        };
    }

    let mut searchable = String::with_capacity(projected_full.len());
    let mut mapped_u16 = vec![0usize; 1];
    let mut synth_sentinel_bytes = BTreeSet::new();
    let mut matching_byte_spans = Vec::new();
    let mut cursor_u16 = 0usize;
    let base_run_ok = match (format_ctx.and_then(|fc| fc.filter), para_resolved.as_ref()) {
        (Some(fmt), Some(resolved)) if fmt.has_run_criteria() => {
            fmt.matches_run(&resolved.default_run_style, None)
        }
        _ => true,
    };
    let mut state = SearchWalkState {
        mode,
        filter,
        searchable: &mut searchable,
        mapped_u16: &mut mapped_u16,
        synth_sentinel_bytes: &mut synth_sentinel_bytes,
        matching_byte_spans: &mut matching_byte_spans,
        cursor_u16: &mut cursor_u16,
        collect_spans: collect_format_spans,
        format_ctx,
        para_resolved: para_resolved.as_ref(),
    };
    walk_searchable_inline(
        &para.children,
        0,
        false,
        block_allow_del_text,
        base_run_ok,
        &mut state,
    );

    VisibleParagraphMap {
        projected_full,
        searchable,
        orig_byte_to_proj_u16: mapped_u16,
        has_vanish_or_synth: !synth_sentinel_bytes.is_empty(),
        synth_sentinel_bytes,
        matching_byte_spans,
        has_run_filter: need_run_spans,
        para_matches: true,
    }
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

fn push_char_mapped(
    state: &mut SearchWalkState<'_>,
    ch: char,
    synthetic_vanish_sep: bool,
    run_ok: bool,
) {
    let u16_len = if synthetic_vanish_sep {
        0
    } else {
        ch.len_utf16()
    };
    let byte_start = state.searchable.len();
    if synthetic_vanish_sep {
        state.synth_sentinel_bytes.insert(byte_start);
    }
    let start_u16 = *state.cursor_u16;
    state.searchable.push(ch);
    let byte_end = state.searchable.len();
    let end_u16 = start_u16 + u16_len;
    state.mapped_u16.resize(byte_end + 1, end_u16);
    state.mapped_u16[byte_start] = start_u16;
    *state.cursor_u16 = end_u16;

    if !synthetic_vanish_sep && run_ok && state.collect_spans {
        if let Some(last) = state.matching_byte_spans.last_mut()
            && last.1 == byte_start
        {
            last.1 = byte_end;
        } else {
            state.matching_byte_spans.push((byte_start, byte_end));
        }
    }
}

fn is_search_suppressed_elem(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::ParagraphProperties
            | NodeKind::RunProperties
            | NodeKind::InstrText
            | NodeKind::FldChar
            | NodeKind::BookmarkStart
            | NodeKind::BookmarkEnd
            | NodeKind::CommentReference
            | NodeKind::MoveFromRangeStart
            | NodeKind::MoveFromRangeEnd
            | NodeKind::MoveToRangeStart
            | NodeKind::MoveToRangeEnd
            | NodeKind::CommentRangeStart
            | NodeKind::CommentRangeEnd
    ) || elem.kind.is_range_marker_kind()
        || (elem.kind == NodeKind::Generic
            && elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "delInstrText" | "instrText" | "fldChar"
            ))
}

fn is_search_container_elem(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::Run | NodeKind::Hyperlink | NodeKind::FldSimple
    ) || (elem.kind == NodeKind::Generic
        && elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "r" | "smartTag" | "dir" | "bdo" | "customXml"
        ))
}

fn walk_searchable_rev_wrapper(
    elem: &OoxmlElement,
    depth: usize,
    in_vanish: bool,
    allow_del_text: bool,
    run_ok: bool,
    state: &mut SearchWalkState<'_>,
) {
    let is_ins_like = elem_is_ins_like(elem);
    let (descend, next_allow_del) = match state.mode {
        MarkupViewMode::NoMarkup | MarkupViewMode::SimpleMarkup => (is_ins_like, false),
        MarkupViewMode::Original => (!is_ins_like, true),
        MarkupViewMode::AllMarkup => {
            if is_ins_like {
                (true, allow_del_text)
            } else {
                let author = elem.wml_attr("author").unwrap_or("");
                let visible = state.filter.show_insertions_deletions
                    && state.filter.is_author_visible(author);
                (visible, true)
            }
        }
    };
    if descend {
        walk_searchable_inline(
            &elem.children,
            depth + 1,
            in_vanish,
            next_allow_del,
            run_ok,
            state,
        );
    }
}

fn emit_searchable_text(
    elem: &OoxmlElement,
    in_vanish: bool,
    run_ok: bool,
    state: &mut SearchWalkState<'_>,
) {
    for t in elem.children.iter().filter_map(OoxmlNode::as_text) {
        if in_vanish {
            *state.cursor_u16 += t.value.encode_utf16().count();
        } else {
            for ch in t.value.chars() {
                push_char_mapped(state, ch, false, run_ok);
            }
        }
    }
}

fn elem_is_wml_run(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::Run || (elem.kind == NodeKind::Generic && elem.is_wml("r"))
}

fn elem_is_del_text(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::DeletedText || (elem.kind == NodeKind::Generic && elem.is_wml("delText"))
}

fn elem_is_text(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::Text || (elem.kind == NodeKind::Generic && elem.is_wml("t"))
}

fn sdt_content_children(elem: &OoxmlElement) -> Option<&[OoxmlNode]> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| {
            c.kind == NodeKind::ContentControlContent
                || (c.kind == NodeKind::Generic && c.is_wml("sdtContent"))
        })
        .map(|c| c.children.as_ref())
}

fn resolve_elem_run_ok(
    elem: &OoxmlElement,
    inherited_run_ok: bool,
    state: &SearchWalkState<'_>,
) -> bool {
    if !state.collect_spans || !elem_is_wml_run(elem) {
        return inherited_run_ok;
    }
    let Some(fc) = state.format_ctx else {
        return inherited_run_ok;
    };
    let Some(fmt) = fc.filter else {
        return inherited_run_ok;
    };
    if !fmt.has_run_criteria() {
        return true;
    }
    let Some(p_resolved) = state.para_resolved else {
        return inherited_run_ok;
    };
    let rpr = elem
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("rPr")));
    let r_style = effective_run_r_style_id(elem, state.mode);
    let resolved = fc.cascade.resolve_run_for_markup_mode(
        &p_resolved.default_run_style,
        r_style,
        rpr.map(|v| &**v),
        state.mode,
    );
    fmt.matches_run(&resolved, r_style)
}

fn walk_searchable_inline(
    nodes: &[OoxmlNode],
    depth: usize,
    in_vanish: bool,
    allow_del_text: bool,
    run_ok: bool,
    state: &mut SearchWalkState<'_>,
) {
    if depth > MAX_INLINE_DEPTH {
        return;
    }
    for elem in nodes.iter().filter_map(OoxmlNode::as_element) {
        walk_searchable_elem(elem, depth, in_vanish, allow_del_text, run_ok, state);
    }
}

fn walk_searchable_elem(
    elem: &OoxmlElement,
    depth: usize,
    in_vanish: bool,
    allow_del_text: bool,
    run_ok: bool,
    state: &mut SearchWalkState<'_>,
) {
    if elem.is_wml("txbxContent") || is_search_suppressed_elem(elem) {
        return;
    }
    if elem_is_ins_like(elem) || elem_is_del_like(elem) {
        walk_searchable_rev_wrapper(elem, depth, in_vanish, allow_del_text, run_ok, state);
        return;
    }
    let next_vanish = in_vanish || (elem_is_wml_run(elem) && run_has_vanish(elem));
    if next_vanish && !in_vanish && !state.searchable.is_empty() {
        push_char_mapped(state, '\u{FFFC}', true, false);
    }
    let next_run_ok = resolve_elem_run_ok(elem, run_ok, state);
    if elem_is_del_text(elem) {
        if allow_del_text {
            emit_searchable_text(elem, next_vanish, next_run_ok, state);
        }
        return;
    }
    if elem_is_text(elem) {
        emit_searchable_text(elem, next_vanish, next_run_ok, state);
        return;
    }
    if let Some(atom_ch) = unit_atom_char(elem) {
        if next_vanish {
            *state.cursor_u16 += 1;
        } else {
            push_char_mapped(state, atom_ch, false, next_run_ok);
        }
        return;
    }
    if elem.kind == NodeKind::ContentControl {
        if let Some(children) = sdt_content_children(elem) {
            walk_searchable_inline(
                children,
                depth + 1,
                next_vanish,
                allow_del_text,
                next_run_ok,
                state,
            );
        }
        return;
    }
    if is_search_container_elem(elem) {
        walk_searchable_inline(
            &elem.children,
            depth + 1,
            next_vanish,
            allow_del_text,
            next_run_ok,
            state,
        );
    }
}

fn unit_atom_char(elem: &OoxmlElement) -> Option<char> {
    if elem.kind == NodeKind::Tab || elem.is_wml("tab") {
        return Some('\t');
    }
    if elem.kind == NodeKind::HardBreak || elem.is_wml("br") || elem.is_wml("cr") {
        let ch = if elem.local_name.as_ref() != "cr" && elem.wml_attr("type") == Some("page") {
            '\u{000C}'
        } else {
            '\n'
        };
        return Some(ch);
    }
    if elem.is_wml("noBreakHyphen") {
        return Some('\u{2011}');
    }
    if elem.is_wml("softHyphen") {
        return Some('\u{00AD}');
    }
    if elem.is_wml("sym") {
        return Some('(');
    }
    if matches!(
        elem.kind,
        NodeKind::Drawing | NodeKind::EmbeddedObject | NodeKind::NoteReference
    ) || elem.is_wml("drawing")
        || elem.is_wml("object")
        || elem.is_wml("footnoteReference")
        || elem.is_wml("endnoteReference")
    {
        return Some('\u{FFFC}');
    }
    None
}

fn compute_utf16_prefix_map(text: &str) -> Vec<usize> {
    let mut map = vec![0usize; text.len() + 1];
    let mut u16 = 0usize;
    for (idx, ch) in text.char_indices() {
        map[idx] = u16;
        u16 += ch.len_utf16();
        let next = idx + ch.len_utf8();
        for slot in &mut map[idx + 1..=next] {
            *slot = u16;
        }
    }
    map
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

fn scan_paragraph_matches(
    ctx: &SearchProjContext<'_>,
    para: &OoxmlElement,
    block_allow_del_text: bool,
    matcher: &SearchMatcher<'_>,
    limit: usize,
    total_steps: &mut usize,
    out: &mut Vec<InternalMatch>,
) -> Result<bool, CommandError> {
    let format_filter = ctx.format_ctx.as_ref().and_then(|fc| fc.filter);
    let collect_spans = matches!(matcher, SearchMatcher::FormatOnly)
        || format_filter.is_some_and(FindFormatFilter::has_run_criteria);
    let map = build_searchable_paragraph(
        para,
        ctx.mode,
        ctx.filter,
        block_allow_del_text,
        ctx.format_ctx.as_ref(),
        collect_spans,
    );
    if !map.para_matches {
        return Ok(false);
    }
    let meta = MatchOutputMeta {
        story: ctx.story,
        part_id: ctx.part_id,
        paragraph_id: para.id,
        comment_id: None,
        comment_author: None,
        replacement_template: ctx.replacement_template,
        match_mode: ctx.match_mode,
        whole_word: ctx.whole_word,
    };
    scan_with_matcher(&meta, &map, matcher, format_filter, limit, total_steps, out)
}

fn scan_with_matcher(
    meta: &MatchOutputMeta<'_>,
    map: &VisibleParagraphMap,
    matcher: &SearchMatcher<'_>,
    format_filter: Option<&FindFormatFilter>,
    limit: usize,
    total_steps: &mut usize,
    out: &mut Vec<InternalMatch>,
) -> Result<bool, CommandError> {
    match matcher {
        SearchMatcher::FormatOnly => {
            Ok(scan_format_only_spans(meta, map, format_filter, limit, out))
        }
        SearchMatcher::Literal(pat) => {
            if map.searchable.is_empty() {
                return Ok(false);
            }
            if pat.match_case {
                Ok(scan_case_sensitive(meta, map, pat, limit, out))
            } else {
                Ok(scan_case_folded(meta, map, pat, limit, out))
            }
        }
        SearchMatcher::Regex(re) => scan_with_regex(meta, map, re, limit, total_steps, out),
    }
}

fn scan_format_only_spans(
    meta: &MatchOutputMeta<'_>,
    map: &VisibleParagraphMap,
    format_filter: Option<&FindFormatFilter>,
    limit: usize,
    out: &mut Vec<InternalMatch>,
) -> bool {
    if map.searchable.is_empty() {
        let allow_empty_para =
            format_filter.is_some_and(|f| !f.has_run_criteria() && f.has_para_criteria());
        if !allow_empty_para {
            return false;
        }
        if limit == 0 {
            return true;
        }
        out.push(build_internal_match(meta, map, (0, 0), None));
        return false;
    }
    let mut added = 0usize;
    for &(s, e) in &map.matching_byte_spans {
        if s >= e {
            continue;
        }
        if added >= limit {
            return true;
        }
        out.push(build_internal_match(meta, map, (s, e), None));
        added += 1;
    }
    false
}

fn scan_with_regex(
    meta: &MatchOutputMeta<'_>,
    map: &VisibleParagraphMap,
    re: &CompiledRegex,
    limit: usize,
    total_steps: &mut usize,
    out: &mut Vec<InternalMatch>,
) -> Result<bool, CommandError> {
    let haystack = &map.searchable;
    if haystack.is_empty() {
        return Ok(false);
    }
    let max_scan = haystack
        .len()
        .saturating_add(1)
        .max(limit.saturating_add(1));
    let (hits, _) = re.find_iter_bounded(haystack, max_scan, total_steps)?;
    let mut boundaries: Option<Vec<usize>> = None;
    let mut added = 0usize;
    for span in hits {
        if map.has_vanish_or_synth
            && spans_synthetic_sep(&map.synth_sentinel_bytes, span.start, span.end)
        {
            continue;
        }
        if meta.whole_word {
            let bounds = boundaries.get_or_insert_with(|| word_boundaries(haystack));
            if !is_boundary(bounds, span.start) || !is_boundary(bounds, span.end) {
                continue;
            }
        }
        if map.has_run_filter && !span_matches_run_format(map, span.start, span.end) {
            continue;
        }
        if added >= limit {
            return Ok(true);
        }
        out.push(build_internal_match(
            meta,
            map,
            (span.start, span.end),
            Some(&span),
        ));
        added += 1;
    }
    Ok(false)
}

fn span_matches_run_format(map: &VisibleParagraphMap, s: usize, e: usize) -> bool {
    let spans = &map.matching_byte_spans;
    if spans.is_empty() {
        return false;
    }
    let idx = spans.partition_point(|&(bs, _)| bs <= s);
    idx > 0 && spans[idx - 1].1 >= e
}

fn build_internal_match(
    meta: &MatchOutputMeta<'_>,
    map: &VisibleParagraphMap,
    byte_range: (usize, usize),
    regex_hit: Option<&RegexSpanMatch>,
) -> InternalMatch {
    let (s, e) = byte_range;
    let start_utf16 = map.orig_byte_to_proj_u16.get(s).copied().unwrap_or(0);
    let end_utf16 = map
        .orig_byte_to_proj_u16
        .get(e)
        .copied()
        .unwrap_or(start_utf16);
    let matched_text = map.searchable.get(s..e).unwrap_or("").to_owned();
    let captures = regex_hit.map_or_else(Vec::new, |hit| {
        hit.captures
            .iter()
            .map(|cap| {
                cap.and_then(|(cs, ce)| map.searchable.get(cs..ce))
                    .unwrap_or("")
                    .to_owned()
            })
            .collect()
    });
    let expanded_replacement = match (meta.replacement_template, regex_hit) {
        (Some(tpl), Some(hit)) => {
            expand_replacement_template(tpl, meta.match_mode, &map.searchable, hit)
        }
        (Some(tpl), None) => tpl.to_owned(),
        (None, _) => String::new(),
    };
    InternalMatch {
        hit: FindMatch {
            story: meta.story.clone(),
            part_id: meta.part_id.clone(),
            paragraph_id: meta.paragraph_id,
            start_utf16,
            end_utf16,
            matched_text,
            paragraph_text: map.projected_full.clone(),
            comment_id: meta.comment_id.map(str::to_owned),
            comment_author: meta.comment_author.map(str::to_owned),
            captures,
        },
        expanded_replacement,
    }
}

fn scan_case_sensitive(
    meta: &MatchOutputMeta<'_>,
    map: &VisibleParagraphMap,
    pattern: &CompiledPattern<'_>,
    limit: usize,
    out: &mut Vec<InternalMatch>,
) -> bool {
    let haystack = &map.searchable;
    let mut boundaries: Option<Vec<usize>> = None;
    let mut cursor = 0usize;
    let mut added = 0usize;

    while let Some(rel) = haystack[cursor..].find(pattern.raw) {
        let s = cursor + rel;
        let e = s + pattern.raw.len();
        if map.has_vanish_or_synth && spans_synthetic_sep(&map.synth_sentinel_bytes, s, e) {
            cursor = next_char_after(haystack, s);
            continue;
        }
        if pattern.whole_word {
            let bounds = boundaries.get_or_insert_with(|| word_boundaries(haystack));
            if !is_boundary(bounds, s) || !is_boundary(bounds, e) {
                cursor = next_char_after(haystack, s);
                continue;
            }
        }
        if map.has_run_filter && !span_matches_run_format(map, s, e) {
            cursor = next_char_after(haystack, s);
            continue;
        }
        if added >= limit {
            return true;
        }
        out.push(build_internal_match(meta, map, (s, e), None));
        added += 1;
        cursor = e;
    }
    false
}

struct FoldedText {
    folded: String,
    byte_to_orig_byte_start: Vec<usize>,
    char_boundary_valid: Vec<bool>,
}

fn build_folded_text(orig: &str) -> FoldedText {
    let mut folded = String::with_capacity(orig.len());
    let mut byte_to_orig_byte_start = Vec::with_capacity(orig.len() + 1);
    let mut char_boundary_valid = Vec::with_capacity(orig.len() + 1);

    for (orig_start, ch) in orig.char_indices() {
        let mut first_lc = true;
        for lc in ch.to_lowercase() {
            let f_start = folded.len();
            folded.push(lc);
            let f_end = folded.len();
            while byte_to_orig_byte_start.len() < f_end {
                byte_to_orig_byte_start.push(orig_start);
                char_boundary_valid.push(false);
            }
            if first_lc {
                char_boundary_valid[f_start] = true;
                first_lc = false;
            }
        }
    }
    byte_to_orig_byte_start.push(orig.len());
    char_boundary_valid.push(true);

    FoldedText {
        folded,
        byte_to_orig_byte_start,
        char_boundary_valid,
    }
}

fn scan_case_folded(
    meta: &MatchOutputMeta<'_>,
    map: &VisibleParagraphMap,
    pattern: &CompiledPattern<'_>,
    limit: usize,
    out: &mut Vec<InternalMatch>,
) -> bool {
    if pattern.folded.is_empty() {
        return false;
    }
    let orig = &map.searchable;
    let ft = build_folded_text(orig);
    let mut boundaries: Option<Vec<usize>> = None;
    let mut cursor = 0usize;
    let mut added = 0usize;

    while let Some(rel) = ft.folded[cursor..].find(&pattern.folded) {
        let fs = cursor + rel;
        let fe = fs + pattern.folded.len();
        if !ft.char_boundary_valid[fs] || !ft.char_boundary_valid[fe] {
            cursor = next_char_after(&ft.folded, fs);
            continue;
        }
        let s = ft.byte_to_orig_byte_start[fs];
        let e = ft.byte_to_orig_byte_start[fe];
        if map.has_vanish_or_synth && spans_synthetic_sep(&map.synth_sentinel_bytes, s, e) {
            cursor = next_char_after(&ft.folded, fs);
            continue;
        }
        if pattern.whole_word {
            let bounds = boundaries.get_or_insert_with(|| word_boundaries(orig));
            if !is_boundary(bounds, s) || !is_boundary(bounds, e) {
                cursor = next_char_after(&ft.folded, fs);
                continue;
            }
        }
        if map.has_run_filter && !span_matches_run_format(map, s, e) {
            cursor = next_char_after(&ft.folded, fs);
            continue;
        }
        if added >= limit {
            return true;
        }
        out.push(build_internal_match(meta, map, (s, e), None));
        added += 1;
        cursor = fe;
    }
    false
}

fn spans_synthetic_sep(sentinels: &BTreeSet<usize>, start: usize, end: usize) -> bool {
    sentinels.range(start..end).next().is_some()
}

fn next_char_after(s: &str, idx: usize) -> usize {
    s[idx..]
        .chars()
        .next()
        .map_or(s.len(), |c| idx + c.len_utf8())
}

pub(crate) fn word_boundaries(s: &str) -> Vec<usize> {
    let mut out: Vec<usize> = s.split_word_bound_indices().map(|(i, _)| i).collect();
    if out.last().copied() != Some(s.len()) {
        out.push(s.len());
    }
    out
}

pub(crate) fn is_boundary(bounds: &[usize], pos: usize) -> bool {
    bounds.binary_search(&pos).is_ok()
}

fn count_elem_tree(
    elem: &OoxmlElement,
    depth: usize,
    scratch: &mut String,
    totals: &mut CountTotals,
) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    if elem.kind == NodeKind::Paragraph {
        scratch.clear();
        collect_visible_para_text(&elem.children, 0, scratch);
        totals.paragraphs = totals.paragraphs.saturating_add(1);
        let breaks = count_visible_line_breaks(&elem.children, 0);
        totals.lines = totals.lines.saturating_add(1usize.saturating_add(breaks));
        accumulate_visible_text_stats(scratch, totals);
        return;
    }
    if is_word_count_skipped_container(elem) {
        return;
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            count_elem_tree(ce, depth + 1, scratch, totals);
        }
    }
}

fn is_word_count_skipped_container(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::ParagraphProperties
            | NodeKind::RunProperties
            | NodeKind::RevisionDelete
            | NodeKind::RevisionMoveFrom
    ) || elem.is_wml("sectPr")
}

fn count_visible_line_breaks(children: &[OoxmlNode], depth: usize) -> usize {
    if depth > MAX_INLINE_DEPTH {
        return 0;
    }
    let mut count = 0usize;
    for child in children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        if is_skipped_visible_elem(elem) {
            continue;
        }
        if elem_is_wml_run(elem) && run_has_vanish(elem) {
            continue;
        }
        if elem.kind == NodeKind::HardBreak || elem.is_wml("br") || elem.is_wml("cr") {
            count = count.saturating_add(1);
            continue;
        }
        count = count.saturating_add(count_visible_line_breaks(&elem.children, depth + 1));
    }
    count
}

fn resolve_notes_part_for_count(pkg: &OoxmlPackage, kind: NoteKind) -> Option<&OoxmlPart> {
    let main_id = pkg.main_part_id();
    let (default_path, rel_type) = match kind {
        NoteKind::Footnote => ("word/footnotes.xml", REL_TYPE_FOOTNOTES),
        NoteKind::Endnote => ("word/endnotes.xml", REL_TYPE_ENDNOTES),
    };
    for rel in pkg.relationships().for_owner(Some(main_id)) {
        if rel.rel_type == rel_type
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && let Some(part) = pkg.part(target)
        {
            return Some(part);
        }
    }
    PartId::new(default_path).ok().and_then(|id| pkg.part(&id))
}

fn is_countable_note_element(elem: &OoxmlElement, expected_tag: &str) -> bool {
    if elem.namespace != XmlNamespace::Wml || elem.local_name.as_ref() != expected_tag {
        return false;
    }
    if matches!(
        elem.wml_attr("type").map(str::trim),
        Some("separator" | "continuationSeparator" | "continuationNotice")
    ) {
        return false;
    }
    elem.wml_attr("id")
        .and_then(|s| s.trim().parse::<i32>().ok())
        .is_some_and(|id| id > 0)
}

fn count_notes_part(
    part: &OoxmlPart,
    expected_tag: &str,
    scratch: &mut String,
    totals: &mut CountTotals,
) {
    for child in &part.root.children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        if is_countable_note_element(elem, expected_tag) {
            count_elem_tree(elem, 0, scratch, totals);
        }
    }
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

fn count_block_lines(blocks: &[BlockBox]) -> usize {
    let mut total = 0usize;
    for blk in blocks {
        let count = match blk {
            BlockBox::Paragraph(p) => p.lines.len().max(1),
            BlockBox::Table(t) => t
                .rows
                .iter()
                .flat_map(|r| r.cells.iter())
                .map(|c| count_block_lines(&c.blocks))
                .sum(),
            BlockBox::SubDocument(_) => 1,
        };
        total = total.saturating_add(count);
    }
    total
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
    seen_cursor: bool,
    before: CountTotals,
    after: CountTotals,
    scratch: String,
}

impl<'a> CursorSplitCtx<'a> {
    fn new(part: &'a OoxmlPart, cursor: &CaretPosition, session: &'a EditorSession) -> Self {
        Self {
            part,
            cursor_para: cursor.paragraph_id,
            cursor_utf16: cursor.utf16_offset,
            mode: session.markup_mode(),
            filter: session.markup_filter(),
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
    body: CountTotals,
    footnotes: CountTotals,
    endnotes: CountTotals,
) -> CursorSplitResult {
    let story = session.selection().story();
    let focus = session.selection().focus();
    match story {
        StoryScope::Body => {
            let mut ctx = CursorSplitCtx::new(session.package().main_part(), &focus, session);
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
        StoryScope::NotesPart { note_kind } if include_notes => {
            split_in_notes_story(session, *note_kind, &focus, body, footnotes, endnotes)
        }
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

fn split_in_notes_story(
    session: &EditorSession,
    note_kind: NoteKind,
    focus: &CaretPosition,
    body: CountTotals,
    footnotes: CountTotals,
    endnotes: CountTotals,
) -> CursorSplitResult {
    let expected_tag = match note_kind {
        NoteKind::Footnote => "footnote",
        NoteKind::Endnote => "endnote",
    };
    let Some(part) = resolve_notes_part_for_count(session.package(), note_kind) else {
        let mut after = body;
        after.add_assign(footnotes);
        after.add_assign(endnotes);
        return CursorSplitResult {
            before: CountTotals::default(),
            after,
        };
    };
    let mut ctx = CursorSplitCtx::new(part, focus, session);
    for child in &part.root.children {
        if let Some(elem) = child.as_element()
            && is_countable_note_element(elem, expected_tag)
        {
            walk_cursor_split_elem(elem, 0, &mut ctx);
        }
    }
    let mut before = body;
    let mut after = CountTotals::default();
    if note_kind == NoteKind::Endnote {
        before.add_assign(footnotes);
    }
    if ctx.seen_cursor {
        before.add_assign(ctx.before);
        after.add_assign(ctx.after);
    } else {
        let target = if note_kind == NoteKind::Footnote {
            footnotes
        } else {
            endnotes
        };
        after.add_assign(target);
    }
    if note_kind == NoteKind::Footnote {
        after.add_assign(endnotes);
    }
    CursorSplitResult { before, after }
}

fn walk_cursor_split_elem(elem: &OoxmlElement, depth: usize, ctx: &mut CursorSplitCtx<'_>) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    if elem.kind == NodeKind::Paragraph {
        if !ctx.seen_cursor && elem.id == ctx.cursor_para {
            ctx.seen_cursor = true;
            split_paragraph_at_cursor(ctx, elem);
        } else {
            ctx.scratch.clear();
            collect_visible_para_text(&elem.children, 0, &mut ctx.scratch);
            let target = if ctx.seen_cursor {
                &mut ctx.after
            } else {
                &mut ctx.before
            };
            accumulate_visible_text_stats(&ctx.scratch, target);
        }
        return;
    }
    if is_word_count_skipped_container(elem) {
        return;
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            walk_cursor_split_elem(ce, depth + 1, ctx);
        }
    }
}

fn split_paragraph_at_cursor(ctx: &mut CursorSplitCtx<'_>, para: &OoxmlElement) {
    let map = ParagraphOffsetMap::build_in_part(ctx.part, para, ctx.mode, ctx.filter);
    let raw = usize::try_from(ctx.cursor_utf16).unwrap_or(0);
    let split_final = map.proj_to_final_insert(raw);

    ctx.scratch.clear();
    let mut cursor_before = 0usize;
    collect_visible_slice(
        &para.children,
        0,
        0,
        split_final,
        &mut cursor_before,
        &mut ctx.scratch,
    );
    accumulate_visible_text_stats(&ctx.scratch, &mut ctx.before);

    ctx.scratch.clear();
    let mut cursor_after = 0usize;
    collect_visible_slice(
        &para.children,
        0,
        split_final,
        usize::MAX,
        &mut cursor_after,
        &mut ctx.scratch,
    );
    accumulate_visible_text_stats(&ctx.scratch, &mut ctx.after);
}

fn accumulate_visible_text_stats(visible: &str, totals: &mut CountTotals) {
    totals.words = totals.words.saturating_add(visible.unicode_words().count());
    for ch in visible.chars() {
        if !matches!(ch, '\n' | '\u{000C}' | '\u{FFFC}') {
            totals.chars_with_spaces = totals.chars_with_spaces.saturating_add(1);
        }
        if !ch.is_whitespace() && ch != '\u{FFFC}' {
            totals.chars_no_spaces = totals.chars_no_spaces.saturating_add(1);
        }
    }
}

fn compute_selection_counts(session: &EditorSession, scratch: &mut String) -> SelectionCountResult {
    let sel = session.selection();
    let story = sel.story();
    let Some(story_store) = session.store().open_story(story) else {
        return SelectionCountResult::default();
    };
    let Some(part) = session.package().part(story_store.target_part_id()) else {
        return SelectionCountResult::default();
    };

    if !sel.table_cells().is_empty() {
        return count_selected_table_cells(part, sel.table_cells(), scratch);
    }
    if sel.is_caret_collapsed() {
        return SelectionCountResult::default();
    }

    let ordered = session.ordered_selection();
    let Ok(pids) = selected_paragraphs(session, story, &ordered) else {
        return SelectionCountResult::default();
    };

    let mode = session.markup_mode();
    let filter = session.markup_filter();
    let mut totals = CountTotals::default();
    for (idx, pid) in pids.iter().enumerate() {
        let Some(para) = find_element_in_part(part, *pid) else {
            continue;
        };
        let map = (idx == 0 || idx + 1 == pids.len())
            .then(|| ParagraphOffsetMap::build_in_part(part, para, mode, filter));
        let s = if idx == 0 {
            let raw = usize::try_from(ordered.start.utf16_offset).unwrap_or(0);
            map.as_ref().map_or(raw, |m| m.proj_to_final_insert(raw))
        } else {
            0
        };
        let e = if idx + 1 == pids.len() {
            let raw = usize::try_from(ordered.end.utf16_offset).unwrap_or(usize::MAX);
            map.as_ref().map_or(raw, |m| m.proj_to_final_insert(raw))
        } else {
            usize::MAX
        };
        scratch.clear();
        let mut cursor_u16 = 0usize;
        collect_visible_slice(&para.children, 0, s, e, &mut cursor_u16, scratch);
        totals.paragraphs = totals.paragraphs.saturating_add(1);
        accumulate_visible_text_stats(scratch, &mut totals);
    }

    SelectionCountResult {
        totals,
        has_selection: totals.paragraphs > 0,
    }
}

fn count_selected_table_cells(
    part: &OoxmlPart,
    cells: &[NodeId],
    scratch: &mut String,
) -> SelectionCountResult {
    let mut seen_paras = BTreeSet::new();
    let mut totals = CountTotals::default();
    for &cid in cells {
        if let Some(cell) = find_element_in_part(part, cid) {
            count_cell_paragraphs(cell, 0, &mut seen_paras, scratch, &mut totals);
        }
    }
    SelectionCountResult {
        totals,
        has_selection: !cells.is_empty(),
    }
}

fn count_cell_paragraphs(
    elem: &OoxmlElement,
    depth: usize,
    seen: &mut BTreeSet<NodeId>,
    scratch: &mut String,
    totals: &mut CountTotals,
) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    if elem.kind == NodeKind::Paragraph {
        if seen.insert(elem.id) {
            scratch.clear();
            collect_visible_para_text(&elem.children, 0, scratch);
            totals.paragraphs = totals.paragraphs.saturating_add(1);
            accumulate_visible_text_stats(scratch, totals);
        }
        return;
    }
    if matches!(
        elem.kind,
        NodeKind::RevisionDelete | NodeKind::RevisionMoveFrom
    ) {
        return;
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            count_cell_paragraphs(ce, depth + 1, seen, scratch, totals);
        }
    }
}

fn collect_visible_slice(
    children: &[OoxmlNode],
    depth: usize,
    range_start: usize,
    range_end: usize,
    cursor_u16: &mut usize,
    out: &mut String,
) {
    collect_visible_slice_nodes(
        children,
        depth,
        false,
        range_start,
        range_end,
        cursor_u16,
        out,
    );
}

fn collect_visible_slice_nodes(
    children: &[OoxmlNode],
    depth: usize,
    vanished: bool,
    range_start: usize,
    range_end: usize,
    cursor_u16: &mut usize,
    out: &mut String,
) {
    if depth > MAX_INLINE_DEPTH {
        return;
    }
    for child in children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        if is_skipped_visible_elem(elem) {
            continue;
        }
        let next_vanish = vanished
            || ((elem.kind == NodeKind::Run
                || (elem.kind == NodeKind::Generic && elem.is_wml("r")))
                && run_has_vanish(elem));
        collect_visible_slice_atom_or_container(
            elem,
            depth,
            next_vanish,
            range_start,
            range_end,
            cursor_u16,
            out,
        );
    }
}

fn collect_visible_slice_atom_or_container(
    elem: &OoxmlElement,
    depth: usize,
    vanished: bool,
    range_start: usize,
    range_end: usize,
    cursor_u16: &mut usize,
    out: &mut String,
) {
    if elem.kind == NodeKind::Text || (elem.kind == NodeKind::Generic && elem.is_wml("t")) {
        for t in elem.children.iter().filter_map(OoxmlNode::as_text) {
            for ch in t.value.chars() {
                let len16 = ch.len_utf16();
                let s = *cursor_u16;
                let e = s + len16;
                *cursor_u16 = e;
                if !vanished && s >= range_start && e <= range_end {
                    out.push(ch);
                }
            }
        }
        return;
    }
    if let Some(ch) = unit_atom_for_word_count(elem) {
        let s = *cursor_u16;
        let e = s + 1;
        *cursor_u16 = e;
        if !vanished && s >= range_start && e <= range_end {
            out.push(ch);
        }
        return;
    }
    if elem.kind == NodeKind::ContentControl {
        if let Some(content) = elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.kind == NodeKind::ContentControlContent || c.is_wml("sdtContent"))
        {
            collect_visible_slice_nodes(
                &content.children,
                depth + 1,
                vanished,
                range_start,
                range_end,
                cursor_u16,
                out,
            );
        }
        return;
    }
    collect_visible_slice_nodes(
        &elem.children,
        depth + 1,
        vanished,
        range_start,
        range_end,
        cursor_u16,
        out,
    );
}

fn unit_atom_for_word_count(elem: &OoxmlElement) -> Option<char> {
    if elem.kind == NodeKind::Tab || elem.is_wml("tab") {
        return Some('\t');
    }
    if elem.kind == NodeKind::HardBreak || elem.is_wml("br") || elem.is_wml("cr") {
        return Some(' ');
    }
    if matches!(
        elem.kind,
        NodeKind::Drawing | NodeKind::EmbeddedObject | NodeKind::NoteReference
    ) || elem.is_wml("drawing")
        || elem.is_wml("object")
        || elem.is_wml("footnoteReference")
        || elem.is_wml("endnoteReference")
        || elem.is_wml("noBreakHyphen")
        || elem.is_wml("softHyphen")
        || elem.is_wml("sym")
    {
        return Some('\u{FFFC}');
    }
    None
}

#[cfg(test)]
mod tests {
    use rocx_layout::CaretPosition;
    use rocx_store::{
        OoxmlPackage, OoxmlProperty, StoryScope, TransactionOptions, TreeDocOp,
        project_final_paragraph_text,
    };

    use super::{FindOptions, compute_word_count, find_all, find_next, replace_all, replace_match};
    use crate::error::CommandError;
    use crate::limits::{MAX_FIND_MATCHES, MAX_FIND_PATTERN_BYTES};
    use crate::selection::DocumentSelection;
    use crate::session::{EditorSession, SessionConfig};

    fn blank_session() -> EditorSession {
        EditorSession::from_package(OoxmlPackage::new_blank(), None, SessionConfig::default())
            .expect("blank session")
    }

    fn para_ids(session: &EditorSession) -> Vec<rocx_contracts::NodeId> {
        session.store().body().index().paragraphs().to_vec()
    }

    fn para_text(session: &EditorSession, idx: usize) -> String {
        let part = session.package().main_part();
        let pid = para_ids(session)[idx];
        let elem = rocx_store::ops::find_element_in_part(part, pid).expect("paragraph");
        project_final_paragraph_text(elem)
    }

    #[test]
    fn find_replace_all_handles_surrogates_whole_word_and_single_undo() {
        let mut session = blank_session();
        let p0 = para_ids(&session)[0];
        let main_part_id = session.package().main_part_id().clone();
        session
            .transact_story(
                StoryScope::Body,
                vec![
                    TreeDocOp::InsertText {
                        paragraph_id: p0,
                        offset: 0,
                        text: "😀 foo foo_bar Foo hidden".to_owned(),
                    },
                    TreeDocOp::SetRunProperties {
                        paragraph_id: p0,
                        start: 2,
                        end: 20,
                        properties: vec![OoxmlProperty::flag("b")],
                    },
                    TreeDocOp::InsertTable {
                        anchor_block_id: p0,
                        insert_after: true,
                        rows: 1,
                        cols: 2,
                        column_widths_twips: None,
                        style_id: None,
                    },
                ],
                TransactionOptions::interactive(),
            )
            .expect("setup text and table");

        let ids = para_ids(&session);
        let cell_p = ids[1];
        let cell2_p = ids[2];
        session
            .transact_story(
                StoryScope::Body,
                vec![
                    TreeDocOp::InsertText {
                        paragraph_id: cell_p,
                        offset: 0,
                        text: "😀 FOO in cell".to_owned(),
                    },
                    TreeDocOp::InsertText {
                        paragraph_id: cell2_p,
                        offset: 0,
                        text: "SecretText".to_owned(),
                    },
                ],
                TransactionOptions::interactive(),
            )
            .expect("populate table cells");

        let p_vanish_id = ids[2];
        assert!(
            find_all(&session, "SecretText", &FindOptions::default())
                .expect("find cell2")
                .iter()
                .all(|m| m.paragraph_id == p_vanish_id)
        );

        // 1. Emoji + UTF-16 offset accuracy: "😀 " = 3 UTF-16 units, so first "foo" starts at 3..6.
        let matches_case = find_all(
            &session,
            "Foo",
            &FindOptions {
                match_case: true,
                whole_word: true,
                ..Default::default()
            },
        )
        .expect("case-sensitive whole word find");
        assert_eq!(matches_case.len(), 1);
        assert_eq!(matches_case[0].paragraph_id, p0);
        // "😀 foo foo_bar " = 2 + 1 + 3 + 1 + 7 + 1 = 15 -> "Foo" at 15..18
        assert_eq!(
            (matches_case[0].start_utf16, matches_case[0].end_utf16),
            (15, 18)
        );

        // 2. Case-insensitive whole word across body paragraph + table cell paragraph.
        let matches_ci_ww = find_all(
            &session,
            "foo",
            &FindOptions {
                match_case: false,
                whole_word: true,
                ..Default::default()
            },
        )
        .expect("case-insensitive whole word find");
        assert_eq!(matches_ci_ww.len(), 3);
        assert_eq!(
            (matches_ci_ww[0].start_utf16, matches_ci_ww[0].end_utf16),
            (3, 6)
        );
        assert_eq!(
            (matches_ci_ww[1].start_utf16, matches_ci_ww[1].end_utf16),
            (15, 18)
        );
        assert_eq!(matches_ci_ww[2].paragraph_id, cell_p);
        assert_eq!(
            (matches_ci_ww[2].start_utf16, matches_ci_ww[2].end_utf16),
            (3, 6)
        );

        // 3. Emoji search checks exact UTF-16 surrogate lengths.
        let emoji_matches =
            find_all(&session, "😀", &FindOptions::default()).expect("emoji search");
        assert_eq!(emoji_matches.len(), 2);
        assert_eq!(
            (emoji_matches[0].start_utf16, emoji_matches[0].end_utf16),
            (0, 2)
        );

        // 4. Atomic single-undo replace_all across same paragraph (2 matches) + table cell (1 match).
        let report = replace_all(
            &mut session,
            "foo",
            "BAR",
            &FindOptions {
                match_case: false,
                whole_word: true,
                ..Default::default()
            },
        )
        .expect("replace_all");
        assert_eq!(report.replaced_count, 3);
        assert!(!report.truncated);
        assert_eq!(para_text(&session, 0), "😀 BAR foo_bar BAR hidden");
        assert_eq!(para_text(&session, 1), "😀 BAR in cell");

        // Single undo restores ALL 3 replacements at once!
        assert!(session.undo().is_some());
        assert_eq!(para_text(&session, 0), "😀 foo foo_bar Foo hidden");
        assert_eq!(para_text(&session, 1), "😀 FOO in cell");

        // 5. find_next wrap-around + replace_match.
        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id: main_part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 16,
                },
            ))
            .expect("caret near end of p0");
        let next = find_next(
            &session,
            "foo",
            &FindOptions {
                match_case: false,
                whole_word: true,
                wrap: true,
                story: None,
                ..Default::default()
            },
        )
        .expect("find_next")
        .expect("should match table cell");
        assert_eq!(next.paragraph_id, cell_p);
        session
            .set_selection(
                DocumentSelection::new(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: main_part_id.clone(),
                        paragraph_id: cell_p,
                        utf16_offset: 6,
                    },
                    CaretPosition {
                        part_id: main_part_id,
                        paragraph_id: cell_p,
                        utf16_offset: 6,
                    },
                )
                .expect("selection"),
            )
            .expect("caret after cell match");
        let wrapped = find_next(
            &session,
            "foo",
            &FindOptions {
                match_case: false,
                whole_word: true,
                wrap: true,
                story: None,
                ..Default::default()
            },
        )
        .expect("find_next wrap")
        .expect("wraps to first match");
        assert_eq!(wrapped.paragraph_id, p0);
        assert_eq!(wrapped.start_utf16, 3);

        // replace_match replaces next match cleanly.
        let replaced = replace_match(
            &mut session,
            "foo",
            "QUX",
            &FindOptions {
                match_case: true,
                whole_word: true,
                wrap: true,
                story: None,
                ..Default::default()
            },
        )
        .expect("replace_match")
        .expect("replaced first lowercase foo");
        assert_eq!(replaced.start_utf16, 3);
        assert_eq!(para_text(&session, 0), "😀 QUX foo_bar Foo hidden");
    }

    #[test]
    fn find_caps_matches_and_rejects_empty_or_oversized_patterns() {
        let mut session = blank_session();
        let p0 = para_ids(&session)[0];
        let repeated = "x ".repeat(MAX_FIND_MATCHES + 50);
        session
            .transact_story(
                StoryScope::Body,
                vec![TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: repeated,
                }],
                TransactionOptions::interactive(),
            )
            .expect("insert many words");

        assert!(matches!(
            find_all(&session, "", &FindOptions::default()),
            Err(CommandError::BadRequest(_))
        ));
        let too_big = "a".repeat(MAX_FIND_PATTERN_BYTES + 1);
        assert!(matches!(
            find_all(&session, &too_big, &FindOptions::default()),
            Err(CommandError::BadRequest(_) | CommandError::PayloadTooLarge(_))
        ));

        let found = find_all(&session, "x", &FindOptions::default()).expect("capped find");
        assert_eq!(found.len(), MAX_FIND_MATCHES);

        let report =
            replace_all(&mut session, "x", "y", &FindOptions::default()).expect("capped replace");
        assert_eq!(report.replaced_count, MAX_FIND_MATCHES);
        assert!(report.truncated);
    }

    #[test]
    fn word_count_counts_document_selection_and_excludes_vanish() {
        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{}">
              <w:body>
                <w:p>
                  <w:r><w:t xml:space="preserve">One two </w:t></w:r>
                  <w:r><w:rPr><w:vanish/></w:rPr><w:t xml:space="preserve">HiddenWord </w:t></w:r>
                  <w:r><w:t>three</w:t></w:r>
                </w:p>
                <w:p><w:r><w:t>four</w:t></w:r></w:p>
                <w:sectPr/>
              </w:body>
            </w:document>"#,
            rocx_store::WML_NS
        );
        let ct = format!(
            r#"<Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/styles.xml" ContentType="{}"/><Override PartName="/word/settings.xml" ContentType="{}"/></Types>"#,
            rocx_store::OPC_CONTENT_TYPES_NS,
            rocx_store::CONTENT_TYPE_RELS,
            rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
            rocx_store::CONTENT_TYPE_STYLES,
            rocx_store::CONTENT_TYPE_SETTINGS
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_OFFICE_DOCUMENT
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="styles.xml"/><Relationship Id="rId2" Type="{}" Target="settings.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_STYLES,
            rocx_store::REL_TYPE_SETTINGS
        );
        let styles = format!(r#"<w:styles xmlns:w="{}"/>"#, rocx_store::WML_NS);
        let settings = format!(r#"<w:settings xmlns:w="{}"/>"#, rocx_store::WML_NS);
        let bytes = rocx_store::write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .expect("zip");
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &rocx_contracts::ResourceLimits::DEFAULT)
            .expect("pkg");
        let mut session =
            EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
        let p0 = para_ids(&session)[0];
        let main_part_id = session.package().main_part_id().clone();

        let wc = compute_word_count(&session);
        assert_eq!(wc.words, 4);
        assert_eq!(wc.paragraphs, 2);
        assert!(!wc.has_selection);

        // Hidden text is excluded from find_all and visible offsets after <w:vanish/> stay exact.
        assert!(
            find_all(&session, "HiddenWord", &FindOptions::default())
                .expect("find hidden")
                .is_empty()
        );
        let visible_after_vanish = find_all(&session, "three", &FindOptions::default())
            .expect("find visible after vanish");
        assert_eq!(visible_after_vanish.len(), 1);
        assert_eq!(
            (
                visible_after_vanish[0].start_utf16,
                visible_after_vanish[0].end_utf16
            ),
            (19, 24)
        );

        session
            .set_selection(
                DocumentSelection::new(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: main_part_id.clone(),
                        paragraph_id: p0,
                        utf16_offset: 0,
                    },
                    CaretPosition {
                        part_id: main_part_id,
                        paragraph_id: p0,
                        utf16_offset: 24,
                    },
                )
                .expect("selection"),
            )
            .expect("select p0 including vanish run");
        let wc_sel = compute_word_count(&session);
        assert!(wc_sel.has_selection);
        assert_eq!(wc_sel.selection_words, 3);
        assert_eq!(wc_sel.selection_chars_no_spaces, 11);
        assert_eq!(wc_sel.selection_paragraphs, 1);

        let base_collapsed = crate::WordCountStats {
            has_selection: false,
            selection_words: 0,
            selection_chars_with_spaces: 0,
            selection_chars_no_spaces: 0,
            selection_paragraphs: 0,
            ..wc_sel
        };
        let fast_sel = super::compute_selection_word_count(&session, &base_collapsed);
        assert_eq!(fast_sel.words, wc_sel.words);
        assert_eq!(fast_sel.chars_with_spaces, wc_sel.chars_with_spaces);
        assert_eq!(fast_sel.chars_no_spaces, wc_sel.chars_no_spaces);
        assert_eq!(fast_sel.paragraphs, wc_sel.paragraphs);
        assert_eq!(fast_sel.has_selection, wc_sel.has_selection);
        assert_eq!(fast_sel.selection_words, wc_sel.selection_words);
        assert_eq!(
            fast_sel.selection_chars_with_spaces,
            wc_sel.selection_chars_with_spaces
        );
        assert_eq!(
            fast_sel.selection_chars_no_spaces,
            wc_sel.selection_chars_no_spaces
        );
        assert_eq!(fast_sel.selection_paragraphs, wc_sel.selection_paragraphs);

        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id: session.package().main_part_id().clone(),
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
            ))
            .expect("collapse selection");
        let full_collapsed = compute_word_count(&session);
        let fast_collapsed = super::compute_selection_word_count(&session, &wc_sel);
        assert!(!fast_collapsed.has_selection);
        assert_eq!(
            fast_collapsed.selection_words,
            full_collapsed.selection_words
        );
        assert_eq!(
            fast_collapsed.selection_chars_with_spaces,
            full_collapsed.selection_chars_with_spaces
        );
        assert_eq!(
            fast_collapsed.selection_chars_no_spaces,
            full_collapsed.selection_chars_no_spaces
        );
        assert_eq!(
            fast_collapsed.selection_paragraphs,
            full_collapsed.selection_paragraphs
        );
    }

    #[test]
    fn replace_all_clamps_collapsed_caret_when_text_shrinks() {
        let mut session = blank_session();
        let p0 = para_ids(&session)[0];
        let main_part_id = session.package().main_part_id().clone();
        session
            .transact_story(
                StoryScope::Body,
                vec![TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "longword longword".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .expect("insert text");
        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id: main_part_id,
                    paragraph_id: p0,
                    utf16_offset: 17,
                },
            ))
            .expect("collapsed caret at end");

        let report = replace_all(&mut session, "longword", "x", &FindOptions::default())
            .expect("shrinking replace_all");
        assert_eq!(report.replaced_count, 2);
        assert_eq!(para_text(&session, 0), "x x");
        assert!(session.selection().is_caret_collapsed());
        assert_eq!(session.selection().focus().utf16_offset, 3);
    }

    #[test]
    fn nested_vanish_pict_page_break_and_greek_sigma_folding_align() {
        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{}">
              <w:body>
                <w:p>
                  <w:r><w:t xml:space="preserve">Alpha </w:t></w:r>
                  <w:hyperlink w:anchor="top"><w:r><w:rPr><w:vanish/></w:rPr><w:t xml:space="preserve">LinkHidden </w:t></w:r><w:r><w:t>Beta</w:t></w:r></w:hyperlink>
                  <w:ins w:id="1" w:author="A" w:date="2026-01-01T00:00:00Z"><w:r><w:rPr><w:vanish/></w:rPr><w:t>InsHidden</w:t></w:r></w:ins>
                  <w:sdt><w:sdtContent><w:r><w:rPr><w:vanish/></w:rPr><w:t>SdtHidden</w:t></w:r><w:r><w:t xml:space="preserve"> Gamma</w:t></w:r></w:sdtContent></w:sdt>
                  <w:r><w:pict/></w:r>
                  <w:r><w:rPr><w:vanish/></w:rPr><w:br w:type="page"/></w:r>
                  <w:r><w:t xml:space="preserve"> ΛΟΓΟΣ </w:t></w:r>
                </w:p>
                <w:sectPr/>
              </w:body>
            </w:document>"#,
            rocx_store::WML_NS
        );
        let ct = format!(
            r#"<Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/styles.xml" ContentType="{}"/><Override PartName="/word/settings.xml" ContentType="{}"/></Types>"#,
            rocx_store::OPC_CONTENT_TYPES_NS,
            rocx_store::CONTENT_TYPE_RELS,
            rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
            rocx_store::CONTENT_TYPE_STYLES,
            rocx_store::CONTENT_TYPE_SETTINGS
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_OFFICE_DOCUMENT
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="styles.xml"/><Relationship Id="rId2" Type="{}" Target="settings.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_STYLES,
            rocx_store::REL_TYPE_SETTINGS
        );
        let bytes = rocx_store::write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            (
                "word/styles.xml".to_owned(),
                format!(r#"<w:styles xmlns:w="{}"/>"#, rocx_store::WML_NS).as_bytes(),
            ),
            (
                "word/settings.xml".to_owned(),
                format!(r#"<w:settings xmlns:w="{}"/>"#, rocx_store::WML_NS).as_bytes(),
            ),
        ])
        .expect("zip");
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &rocx_contracts::ResourceLimits::DEFAULT)
            .expect("pkg");
        let mut session =
            EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
        let p0 = para_ids(&session)[0];
        let main_part_id = session.package().main_part_id().clone();
        let full_u16 = para_text(&session, 0).encode_utf16().count();

        session
            .set_selection(
                DocumentSelection::new(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: main_part_id,
                        paragraph_id: p0,
                        utf16_offset: 0,
                    },
                    CaretPosition {
                        part_id: session.package().main_part_id().clone(),
                        paragraph_id: p0,
                        utf16_offset: u32::try_from(full_u16).unwrap(),
                    },
                )
                .expect("selection"),
            )
            .expect("select entire paragraph");

        let wc = compute_word_count(&session);
        // Visible words: Alpha, Beta, Gamma, ΛΟΓΟΣ -> 4 (nested vanish runs excluded in both doc and selection!).
        assert_eq!(wc.words, 4);
        assert_eq!(wc.selection_words, 4);
        assert_eq!(wc.chars_no_spaces, wc.selection_chars_no_spaces);

        // Case-insensitive search for uppercase Greek word ending in Σ matches ΛΟΓΟΣ at exact offset!
        let greek_hits = find_all(&session, "ΛΟΓΟΣ", &FindOptions::default()).expect("greek find");
        assert_eq!(greek_hits.len(), 1);
        assert_eq!(greek_hits[0].matched_text, "ΛΟΓΟΣ");
        let projected = para_text(&session, 0);
        let expected_u16 = projected
            .find("ΛΟΓΟΣ")
            .map(|b| projected[..b].encode_utf16().count())
            .unwrap();
        assert_eq!(greek_hits[0].start_utf16, expected_u16);
    }

    #[test]
    fn find_and_replace_align_with_markup_mode_and_tracked_authoring() {
        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{}">
              <w:body>
                <w:p>
                  <w:r><w:t xml:space="preserve">Keep </w:t></w:r>
                  <w:del w:id="1" w:author="Bob" w:date="2026-01-01T00:00:00Z"><w:r><w:delText xml:space="preserve">alpha </w:delText></w:r></w:del>
                  <w:ins w:id="2" w:author="Alice" w:date="2026-01-01T00:00:00Z"><w:r><w:t xml:space="preserve">beta </w:t></w:r></w:ins>
                  <w:r><w:t>alpha</w:t></w:r>
                </w:p>
                <w:sectPr/>
              </w:body>
            </w:document>"#,
            rocx_store::WML_NS
        );
        let ct = format!(
            r#"<Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/styles.xml" ContentType="{}"/><Override PartName="/word/settings.xml" ContentType="{}"/></Types>"#,
            rocx_store::OPC_CONTENT_TYPES_NS,
            rocx_store::CONTENT_TYPE_RELS,
            rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
            rocx_store::CONTENT_TYPE_STYLES,
            rocx_store::CONTENT_TYPE_SETTINGS
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_OFFICE_DOCUMENT
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="styles.xml"/><Relationship Id="rId2" Type="{}" Target="settings.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_STYLES,
            rocx_store::REL_TYPE_SETTINGS
        );
        let bytes = rocx_store::write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            (
                "word/styles.xml".to_owned(),
                format!(r#"<w:styles xmlns:w="{}"/>"#, rocx_store::WML_NS).as_bytes(),
            ),
            (
                "word/settings.xml".to_owned(),
                format!(
                    r#"<w:settings xmlns:w="{}"><w:trackRevisions/></w:settings>"#,
                    rocx_store::WML_NS
                )
                .as_bytes(),
            ),
        ])
        .expect("zip");
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &rocx_contracts::ResourceLimits::DEFAULT)
            .expect("pkg");
        let mut session =
            EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
        let p0 = para_ids(&session)[0];

        // Default SessionConfig uses NoMarkup: only live "alpha" at 10..15 ("Keep " + "beta ").
        let no_markup_hits =
            find_all(&session, "alpha", &FindOptions::default()).expect("find nomarkup");
        assert_eq!(no_markup_hits.len(), 1);
        assert_eq!(
            (no_markup_hits[0].start_utf16, no_markup_hits[0].end_utf16),
            (10, 15)
        );

        // In AllMarkup, find_all locates BOTH deleted "alpha" (at 5..10) and live "alpha" (at 16..21).
        session.set_markup_mode(rocx_contracts::MarkupViewMode::AllMarkup);
        let all_hits = find_all(&session, "alpha", &FindOptions::default()).expect("find all");
        assert_eq!(all_hits.len(), 2);
        assert_eq!((all_hits[0].start_utf16, all_hits[0].end_utf16), (5, 10));
        assert_eq!((all_hits[1].start_utf16, all_hits[1].end_utf16), (16, 21));

        // In Original mode, <w:ins> is hidden so live "alpha" moves left to offset 11..16.
        session.set_markup_mode(rocx_contracts::MarkupViewMode::Original);
        let orig_hits = find_all(&session, "alpha", &FindOptions::default()).expect("find orig");
        assert_eq!(orig_hits.len(), 2);
        assert_eq!((orig_hits[0].start_utf16, orig_hits[0].end_utf16), (5, 10));
        assert_eq!((orig_hits[1].start_utf16, orig_hits[1].end_utf16), (11, 16));

        // Switching back to AllMarkup, replace_all skips deleted-only "alpha" and tracks replacing live "alpha".
        session.set_markup_mode(rocx_contracts::MarkupViewMode::AllMarkup);
        let report = replace_all(&mut session, "alpha", "gamma", &FindOptions::default())
            .expect("replace_all");
        assert_eq!(report.replaced_count, 1);
        assert_eq!(para_text(&session, 0), "Keep beta gamma");
        let para =
            rocx_store::ops::find_element_in_part(session.package().main_part(), p0).unwrap();
        let proj_all = session.project_paragraph_text(para);
        assert!(proj_all.contains("alpha "));
        assert!(proj_all.contains("gamma"));

        // Undo restores the tracked replacement cleanly.
        assert!(session.undo().is_some());
        assert_eq!(para_text(&session, 0), "Keep beta alpha");
    }

    #[test]
    fn block_deleted_paragraphs_project_and_search_across_markup_modes() {
        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{}">
              <w:body>
                <w:p><w:r><w:t>KeepLive</w:t></w:r></w:p>
                <w:del w:id="1" w:author="Bob" w:date="2026-11-22T00:00:00Z">
                  <w:p><w:r><w:delText>DeletedBlockWord</w:delText></w:r></w:p>
                </w:del>
                <w:sectPr/>
              </w:body>
            </w:document>"#,
            rocx_store::WML_NS
        );
        let ct = format!(
            r#"<Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/styles.xml" ContentType="{}"/><Override PartName="/word/settings.xml" ContentType="{}"/></Types>"#,
            rocx_store::OPC_CONTENT_TYPES_NS,
            rocx_store::CONTENT_TYPE_RELS,
            rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
            rocx_store::CONTENT_TYPE_STYLES,
            rocx_store::CONTENT_TYPE_SETTINGS
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_OFFICE_DOCUMENT
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="styles.xml"/><Relationship Id="rId2" Type="{}" Target="settings.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_STYLES,
            rocx_store::REL_TYPE_SETTINGS
        );
        let bytes = rocx_store::write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            (
                "word/styles.xml".to_owned(),
                format!(r#"<w:styles xmlns:w="{}"/>"#, rocx_store::WML_NS).as_bytes(),
            ),
            (
                "word/settings.xml".to_owned(),
                format!(r#"<w:settings xmlns:w="{}"/>"#, rocx_store::WML_NS).as_bytes(),
            ),
        ])
        .expect("zip");
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &rocx_contracts::ResourceLimits::DEFAULT)
            .expect("pkg");
        let mut session =
            EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
        let del_pid = para_ids(&session)[1];

        for hidden_mode in [
            rocx_contracts::MarkupViewMode::NoMarkup,
            rocx_contracts::MarkupViewMode::SimpleMarkup,
        ] {
            session.set_markup_mode(hidden_mode);
            let del_para =
                rocx_store::ops::find_element_in_part(session.package().main_part(), del_pid)
                    .unwrap();
            assert_eq!(session.project_paragraph_text(del_para), "");
            assert!(
                find_all(&session, "DeletedBlockWord", &FindOptions::default())
                    .expect("find hidden")
                    .is_empty()
            );
        }

        for visible_mode in [
            rocx_contracts::MarkupViewMode::AllMarkup,
            rocx_contracts::MarkupViewMode::Original,
        ] {
            session.set_markup_mode(visible_mode);
            let del_para =
                rocx_store::ops::find_element_in_part(session.package().main_part(), del_pid)
                    .unwrap();
            assert_eq!(session.project_paragraph_text(del_para), "DeletedBlockWord");
            let hits = find_all(&session, "DeletedBlockWord", &FindOptions::default())
                .expect("find block del");
            assert_eq!(hits.len(), 1, "expected hit in {visible_mode:?}");
            assert_eq!(hits[0].paragraph_id, del_pid);
            assert_eq!((hits[0].start_utf16, hits[0].end_utf16), (0, 16));
            assert_eq!(hits[0].matched_text, "DeletedBlockWord");
        }

        // Hidden author filter in AllMarkup hides the deleted paragraph again.
        session.set_markup_mode(rocx_contracts::MarkupViewMode::AllMarkup);
        let mut hide_bob = rocx_contracts::MarkupFilter::default();
        hide_bob.hidden_authors.insert("Bob".to_owned());
        session.set_markup_filter(hide_bob);
        let del_para =
            rocx_store::ops::find_element_in_part(session.package().main_part(), del_pid).unwrap();
        assert_eq!(session.project_paragraph_text(del_para), "");
        assert!(
            find_all(&session, "DeletedBlockWord", &FindOptions::default())
                .expect("find filtered")
                .is_empty()
        );
    }

    #[test]
    fn word_count_reports_lines_cursor_split_and_footnote_toggle() {
        use rocx_contracts::CommandId;
        use rocx_store::{LifecycleOp, NoteKind};

        use super::word_count_with_options;
        use crate::commands::CommandRequest;

        let mut session = blank_session();
        let p0 = para_ids(&session)[0];
        let main_part_id = session.package().main_part_id().clone();
        session
            .transact_story(
                StoryScope::Body,
                vec![
                    TreeDocOp::InsertText {
                        paragraph_id: p0,
                        offset: 0,
                        text: "Alpha beta".to_owned(),
                    },
                    TreeDocOp::SplitParagraph {
                        paragraph_id: p0,
                        offset: 10,
                        tail_style_id: None,
                    },
                ],
                TransactionOptions::interactive(),
            )
            .expect("insert and split");
        let p1 = para_ids(&session)[1];
        session
            .transact_story(
                StoryScope::Body,
                vec![TreeDocOp::InsertText {
                    paragraph_id: p1,
                    offset: 0,
                    text: "Gamma delta".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .expect("insert second paragraph");

        // Caret between paragraph 1 and paragraph 2 (start of p1).
        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id: main_part_id.clone(),
                    paragraph_id: p1,
                    utf16_offset: 0,
                },
            ))
            .expect("caret at start of p1");

        let wc = word_count_with_options(&session, true);
        assert_eq!(wc.words, 4);
        assert_eq!(wc.paragraphs, 2);
        assert!(wc.lines >= wc.paragraphs);
        assert_eq!(wc.words_before_cursor, 2);
        assert_eq!(wc.words_after_cursor, 2);
        assert_eq!(wc.words_before_cursor + wc.words_after_cursor, wc.words);
        assert_eq!(
            wc.chars_before_cursor + wc.chars_after_cursor,
            wc.chars_with_spaces
        );

        // Mid-paragraph cursor after "Alpha " splits within p0.
        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id: main_part_id,
                    paragraph_id: p0,
                    utf16_offset: 6,
                },
            ))
            .expect("caret after Alpha ");
        let wc_mid = word_count_with_options(&session, true);
        assert_eq!(wc_mid.words_before_cursor, 1);
        assert_eq!(wc_mid.words_after_cursor, 3);
        assert_eq!(
            wc_mid.chars_before_cursor + wc_mid.chars_after_cursor,
            wc_mid.chars_with_spaces
        );

        // Add a footnote and verify toggle changes totals.
        session
            .apply_lifecycle_op(
                &LifecycleOp::InsertNote {
                    note_kind: NoteKind::Footnote,
                    paragraph_id: p0,
                    offset: 5,
                    text: "Footnote extra words".to_owned(),
                },
                TransactionOptions::interactive(),
            )
            .expect("insert footnote");

        let with_notes = word_count_with_options(&session, true);
        assert!(with_notes.include_footnotes_endnotes);
        assert_eq!(with_notes.words, 7);
        assert_eq!(with_notes.paragraphs, 3);
        assert!(with_notes.lines >= with_notes.paragraphs);

        let without_notes = word_count_with_options(&session, false);
        assert!(!without_notes.include_footnotes_endnotes);
        assert_eq!(without_notes.words, 4);
        assert_eq!(without_notes.paragraphs, 2);
        assert_ne!(with_notes.words, without_notes.words);

        // Command wiring accepts optional `includeNotes`.
        let cmd_out = session
            .execute_command(CommandRequest::new(
                CommandId::new("doc.wordCount").unwrap(),
                serde_json::json!({ "includeNotes": false }),
            ))
            .expect("doc.wordCount");
        assert_eq!(cmd_out.data["words"], 4);
        assert_eq!(cmd_out.data["includeFootnotesEndnotes"], false);

        // Endnote + layout lines + cursor inside footnote edge cases.
        assert_endnote_layout_and_note_cursor(&mut session, p1);
    }

    fn assert_endnote_layout_and_note_cursor(
        session: &mut EditorSession,
        p1: rocx_contracts::NodeId,
    ) {
        use rocx_store::{LifecycleOp, NoteKind};

        use super::word_count_with_options;

        session
            .apply_lifecycle_op(
                &LifecycleOp::InsertNote {
                    note_kind: NoteKind::Endnote,
                    paragraph_id: p1,
                    offset: 5,
                    text: "Endnote tail".to_owned(),
                },
                TransactionOptions::interactive(),
            )
            .expect("insert endnote");
        let _ = session.ensure_layout().expect("layout");
        let laid_out = word_count_with_options(session, true);
        assert!(laid_out.pages >= 1);
        assert!(laid_out.lines >= laid_out.paragraphs);
        assert_eq!(laid_out.words, 9);

        let fn_part_id = rocx_contracts::PartId::new("word/footnotes.xml").unwrap();
        let fn_part = session.package().part(&fn_part_id).expect("footnotes part");
        let fn_note = fn_part
            .root
            .children
            .iter()
            .filter_map(rocx_store::OoxmlNode::as_element)
            .find(|el| super::is_countable_note_element(el, "footnote"))
            .expect("countable footnote");
        let fn_para = fn_note
            .children
            .iter()
            .filter_map(rocx_store::OoxmlNode::as_element)
            .find(|el| el.kind == rocx_store::NodeKind::Paragraph)
            .expect("footnote paragraph")
            .id;
        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::NotesPart {
                    note_kind: NoteKind::Footnote,
                },
                CaretPosition {
                    part_id: fn_part_id,
                    paragraph_id: fn_para,
                    utf16_offset: 0,
                },
            ))
            .expect("caret in footnote");
        let in_note = word_count_with_options(session, true);
        assert_eq!(in_note.words_before_cursor, 4);
        assert_eq!(in_note.words_after_cursor, 5);
        assert_eq!(
            in_note.words_before_cursor + in_note.words_after_cursor,
            in_note.words
        );
        assert_eq!(
            in_note.chars_before_cursor + in_note.chars_after_cursor,
            in_note.chars_with_spaces
        );
    }

    #[test]
    fn find_replace_regex_and_wildcard_expand_captures_atomically_with_tracked_changes() {
        use rocx_contracts::FindMatchMode;
        use rocx_store::{serialize_ooxml_part, validate_package_invariants};

        use super::{FindFormatFilter, ReplaceFormatSpec};

        let mut session = blank_session();
        let p0 = para_ids(&session)[0];
        session
            .transact_story(
                StoryScope::Body,
                vec![
                    TreeDocOp::InsertText {
                        paragraph_id: p0,
                        offset: 0,
                        text: "alpha 10 beta 20; Smith, Jane".to_owned(),
                    },
                    TreeDocOp::SetTrackRevisions { enabled: true },
                ],
                TransactionOptions::interactive(),
            )
            .expect("setup text and tracking");

        // 1. Regex find & replace with capture expansion ($2-$1) under Track Changes.
        let regex_opts = FindOptions {
            match_mode: FindMatchMode::Regex,
            find_format: Some(FindFormatFilter::default()),
            replace_format: Some(ReplaceFormatSpec::default()),
            ..Default::default()
        };
        let hits = find_all(&session, r"(\w+)\s+(\d+)", &regex_opts).expect("regex find");
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].captures, vec!["alpha".to_owned(), "10".to_owned()]);
        assert_eq!(hits[1].captures, vec!["beta".to_owned(), "20".to_owned()]);

        let report = replace_all(&mut session, r"(\w+)\s+(\d+)", "$2-$1", &regex_opts)
            .expect("regex replace");
        assert_eq!(report.replaced_count, 2);
        assert_eq!(para_text(&session, 0), "10-alpha 20-beta; Smith, Jane");
        let xml = String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
            .unwrap();
        assert!(xml.contains("<w:del "));
        assert!(xml.contains("<w:ins "));
        validate_package_invariants(session.package()).expect("valid package after regex replace");

        // Single undo restores all regex replacements atomically.
        assert!(session.undo().is_some());
        assert_eq!(para_text(&session, 0), "alpha 10 beta 20; Smith, Jane");

        // 2. Wildcard find & replace with capture expansion (\2 \1) under Track Changes.
        let wc_opts = FindOptions {
            match_mode: FindMatchMode::Wildcard,
            ..Default::default()
        };
        let wc_report = replace_all(&mut session, "(Smith), (Jane)", r"\2 \1", &wc_opts)
            .expect("wildcard replace");
        assert_eq!(wc_report.replaced_count, 1);
        assert_eq!(para_text(&session, 0), "alpha 10 beta 20; Jane Smith");
        validate_package_invariants(session.package())
            .expect("valid package after wildcard replace");

        assert!(session.undo().is_some());
        assert_eq!(para_text(&session, 0), "alpha 10 beta 20; Smith, Jane");
    }

    #[test]
    fn find_replace_by_formatting_and_style_works_with_and_without_query_text() {
        use rocx_store::validate_package_invariants;

        use super::{FindFormatFilter, ReplaceFormatSpec};

        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{}">
              <w:body>
                <w:p>
                  <w:pPr><w:pStyle w:val="Heading1"/></w:pPr>
                  <w:r><w:t xml:space="preserve">Note: </w:t></w:r>
                  <w:r><w:rPr><w:b/></w:rPr><w:t>bold</w:t></w:r>
                  <w:r><w:t xml:space="preserve"> plain</w:t></w:r>
                </w:p>
                <w:p>
                  <w:pPr><w:pStyle w:val="Heading2"/></w:pPr>
                  <w:r><w:t>Note section two</w:t></w:r>
                </w:p>
                <w:p>
                  <w:pPr><w:pStyle w:val="Normal"/></w:pPr>
                  <w:r><w:rPr><w:b/></w:rPr><w:t>bold2</w:t></w:r>
                </w:p>
                <w:sectPr/>
              </w:body>
            </w:document>"#,
            rocx_store::WML_NS
        );
        let styles_xml = format!(
            r#"<w:styles xmlns:w="{}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
              <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/></w:style>
              <w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:basedOn w:val="Normal"/></w:style>
              <w:style w:type="paragraph" w:styleId="Heading3"><w:name w:val="heading 3"/><w:basedOn w:val="Normal"/></w:style>
            </w:styles>"#,
            rocx_store::WML_NS
        );
        let ct = format!(
            r#"<Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/styles.xml" ContentType="{}"/><Override PartName="/word/settings.xml" ContentType="{}"/></Types>"#,
            rocx_store::OPC_CONTENT_TYPES_NS,
            rocx_store::CONTENT_TYPE_RELS,
            rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
            rocx_store::CONTENT_TYPE_STYLES,
            rocx_store::CONTENT_TYPE_SETTINGS
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_OFFICE_DOCUMENT
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="styles.xml"/><Relationship Id="rId2" Type="{}" Target="settings.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_STYLES,
            rocx_store::REL_TYPE_SETTINGS
        );
        let bytes = rocx_store::write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            (
                "word/settings.xml".to_owned(),
                format!(r#"<w:settings xmlns:w="{}"/>"#, rocx_store::WML_NS).as_bytes(),
            ),
        ])
        .expect("zip");
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &rocx_contracts::ResourceLimits::DEFAULT)
            .expect("pkg");
        let mut session =
            EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
        let ids = para_ids(&session);

        // 1. Empty query + find_format { bold: true } locates both bold spans.
        let bold_opts = FindOptions {
            find_format: Some(FindFormatFilter {
                bold: Some(true),
                ..Default::default()
            }),
            ..Default::default()
        };
        let bold_hits = find_all(&session, "", &bold_opts).expect("bold format scan");
        assert_eq!(bold_hits.len(), 2);
        assert_eq!(bold_hits[0].matched_text, "bold");
        assert_eq!(bold_hits[1].matched_text, "bold2");

        // 2. Non-empty query "Note" filtered by para_style_id = Heading1 finds only p0.
        let h1_opts = FindOptions {
            find_format: Some(FindFormatFilter {
                para_style_id: Some("Heading1".to_owned()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let h1_hits = find_all(&session, "Note", &h1_opts).expect("Heading1 Note scan");
        assert_eq!(h1_hits.len(), 1);
        assert_eq!(h1_hits[0].paragraph_id, ids[0]);

        // 3. Format-only replacement: Heading2 -> Heading3 + italic (empty query + empty replacement).
        let h2_to_h3_opts = FindOptions {
            find_format: Some(FindFormatFilter {
                para_style_id: Some("Heading2".to_owned()),
                ..Default::default()
            }),
            replace_format: Some(ReplaceFormatSpec {
                para_style_id: Some("Heading3".to_owned()),
                italic: Some(true),
                ..Default::default()
            }),
            ..Default::default()
        };
        let rep = replace_all(&mut session, "", "", &h2_to_h3_opts).expect("Heading2 -> Heading3");
        assert_eq!(rep.replaced_count, 1);
        assert_eq!(para_text(&session, 1), "Note section two");
        validate_package_invariants(session.package()).expect("valid package after format replace");

        let cascade = session.style_cascade();
        let p1 = rocx_store::ops::find_element_in_part(session.package().main_part(), ids[1])
            .expect("p1");
        let p1_ppr = p1
            .children
            .iter()
            .find_map(|c| c.as_element().filter(|e| e.is_wml("pPr")));
        let resolved_p1 = cascade.resolve_paragraph(None, p1_ppr.map(|v| &**v), None);
        assert_eq!(resolved_p1.style_id.as_deref(), Some("Heading3"));
        let r0 = p1
            .children
            .iter()
            .filter_map(rocx_store::OoxmlNode::as_element)
            .find(|e| e.kind == rocx_store::NodeKind::Run)
            .expect("run");
        let rpr = r0
            .children
            .iter()
            .find_map(|c| c.as_element().filter(|e| e.is_wml("rPr")));
        let resolved_r0 =
            cascade.resolve_run(&resolved_p1.default_run_style, None, rpr.map(|v| &**v));
        assert!(resolved_r0.is_italic());

        // Single undo restores Heading2 and removes italic.
        assert!(session.undo().is_some());
        let p1_after_undo =
            rocx_store::ops::find_element_in_part(session.package().main_part(), ids[1])
                .expect("p1 undo");
        let p1_ppr_undo = p1_after_undo
            .children
            .iter()
            .find_map(|c| c.as_element().filter(|e| e.is_wml("pPr")));
        let resolved_undo =
            session
                .style_cascade()
                .resolve_paragraph(None, p1_ppr_undo.map(|v| &**v), None);
        assert_eq!(resolved_undo.style_id.as_deref(), Some("Heading2"));
    }

    #[test]
    fn find_replace_in_comments_filters_by_author_replaces_atomically_and_respects_readonly() {
        use rocx_contracts::FindScope;
        use rocx_store::{
            DocumentProtectionEdit, LifecycleOp, StoreRejection, list_comments,
            validate_package_invariants,
        };

        let mut session = blank_session();
        let p0 = para_ids(&session)[0];
        session
            .transact_story(
                StoryScope::Body,
                vec![
                    TreeDocOp::InsertText {
                        paragraph_id: p0,
                        offset: 0,
                        text: "Body todo text".to_owned(),
                    },
                    TreeDocOp::CreateComment {
                        comment_id: "1".to_owned(),
                        para_id: "00000010".to_owned(),
                        author: "Alice".to_owned(),
                        initials: "AL".to_owned(),
                        date: "2026-11-26T00:00:00Z".to_owned(),
                        text: "Alice todo one and todo two".to_owned(),
                        anchor_paragraph_id: p0,
                        start: 0,
                        end: 4,
                    },
                    TreeDocOp::CreateComment {
                        comment_id: "2".to_owned(),
                        para_id: "00000011".to_owned(),
                        author: "Bob".to_owned(),
                        initials: "BB".to_owned(),
                        date: "2026-11-26T00:01:00Z".to_owned(),
                        text: "Bob todo note".to_owned(),
                        anchor_paragraph_id: p0,
                        start: 5,
                        end: 9,
                    },
                ],
                TransactionOptions::interactive(),
            )
            .expect("setup body and comments");

        // 1. FindScope::Comments with author filter finds only Alice's comment matches.
        let alice_opts = FindOptions {
            scope: FindScope::Comments,
            comment_author: Some("Alice".to_owned()),
            ..Default::default()
        };
        let alice_hits = find_all(&session, "todo", &alice_opts).expect("find Alice comments");
        assert_eq!(alice_hits.len(), 2);
        assert!(
            alice_hits
                .iter()
                .all(|h| h.comment_id.as_deref() == Some("1")
                    && h.comment_author.as_deref() == Some("Alice"))
        );

        // 2. FindScope::DocumentAndComments finds body + all comment matches.
        let both_opts = FindOptions {
            scope: FindScope::DocumentAndComments,
            ..Default::default()
        };
        let both_hits = find_all(&session, "todo", &both_opts).expect("find doc and comments");
        assert_eq!(both_hits.len(), 4);
        assert!(both_hits[0].comment_id.is_none());
        assert_eq!(both_hits[1].comment_id.as_deref(), Some("1"));
        assert_eq!(both_hits[3].comment_id.as_deref(), Some("2"));

        // 3. Replace all in Alice's comments updates both occurrences in one atomic undo step.
        let rep = replace_all(&mut session, "todo", "done", &alice_opts).expect("replace comments");
        assert_eq!(rep.replaced_count, 2);
        let comments_after = list_comments(session.package());
        assert_eq!(comments_after[0].text, "Alice done one and done two");
        assert_eq!(comments_after[1].text, "Bob todo note");
        assert_eq!(para_text(&session, 0), "Body todo text");
        validate_package_invariants(session.package())
            .expect("valid package after comment replace");

        // Single undo restores Alice's original comment text.
        assert!(session.undo().is_some());
        assert_eq!(
            list_comments(session.package())[0].text,
            "Alice todo one and todo two"
        );

        // 4. ReadOnly document protection rejects comment replacement cleanly.
        session
            .apply_lifecycle_op(
                &LifecycleOp::SetDocumentProtection {
                    edit: DocumentProtectionEdit::ReadOnly,
                    enforced: true,
                    formatting_restrictions: None,
                },
                TransactionOptions::interactive(),
            )
            .expect("enable ReadOnly");
        let err = replace_all(&mut session, "todo", "done", &alice_opts)
            .expect_err("ReadOnly must reject comment replacement");
        assert!(matches!(
            err,
            CommandError::Rejected(StoreRejection::DocumentProtected)
        ));
    }

    #[test]
    fn find_format_filter_and_replace_format_cover_all_fields_and_preserve_existing() {
        use rocx_contracts::FindMatchMode;
        use rocx_store::validate_package_invariants;

        use super::{FindFormatFilter, ReplaceFormatSpec};

        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="{}">
              <w:body>
                <w:p>
                  <w:pPr><w:pStyle w:val="Normal"/><w:jc w:val="center"/></w:pPr>
                  <w:r>
                    <w:rPr>
                      <w:rStyle w:val="Emph"/>
                      <w:rFonts w:ascii="Georgia" w:hAnsi="Georgia"/>
                      <w:sz w:val="28"/>
                      <w:color w:val="FF0000"/>
                      <w:highlight w:val="yellow"/>
                      <w:b/>
                      <w:u w:val="single"/>
                      <w:strike/>
                    </w:rPr>
                    <w:t>PartOne</w:t>
                  </w:r>
                  <w:r>
                    <w:rPr>
                      <w:rStyle w:val="Emph"/>
                      <w:rFonts w:ascii="Georgia" w:hAnsi="Georgia"/>
                      <w:sz w:val="28"/>
                      <w:color w:val="FF0000"/>
                      <w:highlight w:val="yellow"/>
                      <w:b/>
                      <w:u w:val="single"/>
                      <w:strike/>
                    </w:rPr>
                    <w:t>PartTwo</w:t>
                  </w:r>
                  <w:r><w:rPr><w:vanish/></w:rPr><w:t>Hidden</w:t></w:r>
                  <w:r>
                    <w:rPr><w:b/><w:color w:val="FF0000"/></w:rPr>
                    <w:t>AfterVanish</w:t>
                  </w:r>
                </w:p>
                <w:p><w:pPr><w:pStyle w:val="EmptyH2"/></w:pPr></w:p>
                <w:sectPr/>
              </w:body>
            </w:document>"#,
            rocx_store::WML_NS
        );
        let styles_xml = format!(
            r#"<w:styles xmlns:w="{}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
              <w:style w:type="paragraph" w:styleId="EmptyH2"><w:name w:val="EmptyH2"/></w:style>
              <w:style w:type="paragraph" w:styleId="TargetH3"><w:name w:val="TargetH3"/><w:rPr><w:b/></w:rPr></w:style>
              <w:style w:type="character" w:styleId="Emph"><w:name w:val="Emph"/><w:rPr><w:i/></w:rPr></w:style>
              <w:style w:type="character" w:styleId="StrongChar"><w:name w:val="StrongChar"/></w:style>
            </w:styles>"#,
            rocx_store::WML_NS
        );
        let ct = format!(
            r#"<Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/styles.xml" ContentType="{}"/><Override PartName="/word/settings.xml" ContentType="{}"/></Types>"#,
            rocx_store::OPC_CONTENT_TYPES_NS,
            rocx_store::CONTENT_TYPE_RELS,
            rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
            rocx_store::CONTENT_TYPE_STYLES,
            rocx_store::CONTENT_TYPE_SETTINGS
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_OFFICE_DOCUMENT
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="styles.xml"/><Relationship Id="rId2" Type="{}" Target="settings.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_STYLES,
            rocx_store::REL_TYPE_SETTINGS
        );
        let bytes = rocx_store::write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            (
                "word/settings.xml".to_owned(),
                format!(r#"<w:settings xmlns:w="{}"/>"#, rocx_store::WML_NS).as_bytes(),
            ),
        ])
        .expect("zip");
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &rocx_contracts::ResourceLimits::DEFAULT)
            .expect("pkg");
        let mut session =
            EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");

        // 1. Validate all-fields FindFormatFilter coalesces adjacent PartOne+PartTwo across runs.
        let full_filter = FindFormatFilter {
            bold: Some(true),
            italic: Some(true),
            underline: Some(true),
            strike: Some(true),
            font_family: Some("georgia".to_owned()),
            font_size_pt: Some(14.0),
            color_hex: Some("#ff0000".to_owned()),
            highlight: Some("yellow".to_owned()),
            para_style_id: Some("Normal".to_owned()),
            para_style_ids: None,
            char_style_id: Some("Emph".to_owned()),
            alignment: Some("center".to_owned()),
        };
        assert!(!full_filter.is_empty());
        full_filter.validate().expect("valid filter");

        let hits = find_all(
            &session,
            "",
            &FindOptions {
                match_mode: FindMatchMode::Regex,
                find_format: Some(full_filter),
                ..Default::default()
            },
        )
        .expect("coalesced format find");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].matched_text, "PartOnePartTwo");

        // 2. Bold scan splits cleanly across <w:vanish/> sentinel into two separate matches!
        let bold_hits = find_all(
            &session,
            "",
            &FindOptions {
                find_format: Some(FindFormatFilter {
                    bold: Some(true),
                    color_hex: Some("FF0000".to_owned()),
                    ..Default::default()
                }),
                ..Default::default()
            },
        )
        .expect("bold across vanish");
        assert_eq!(bold_hits.len(), 2);
        assert_eq!(bold_hits[0].matched_text, "PartOnePartTwo");
        assert_eq!(bold_hits[1].matched_text, "AfterVanish");

        // 3. Replace text + all ReplaceFormatSpec fields preserves non-overridden bold and clears highlight="none".
        let repl_spec = ReplaceFormatSpec {
            bold: Some(false),
            italic: Some(false),
            underline: Some(false),
            strike: Some(false),
            font_family: Some("Calibri".to_owned()),
            font_size_pt: Some(11.5),
            color_hex: Some("auto".to_owned()),
            highlight: Some("none".to_owned()),
            para_style_id: Some("TargetH3".to_owned()),
            char_style_id: Some("StrongChar".to_owned()),
            alignment: Some("justify".to_owned()),
        };
        assert!(!repl_spec.is_empty());
        repl_spec.validate().expect("valid replace spec");
        let rep = replace_match(
            &mut session,
            "Part(One)",
            "Item-$1",
            &FindOptions {
                match_mode: FindMatchMode::Regex,
                find_format: Some(FindFormatFilter {
                    char_style_id: Some("Emph".to_owned()),
                    ..Default::default()
                }),
                replace_format: Some(repl_spec),
                ..Default::default()
            },
        )
        .expect("replace with full spec")
        .expect("matched PartOne");
        assert_eq!(rep.matched_text, "PartOne");
        assert_eq!(para_text(&session, 0), "Item-OnePartTwoHiddenAfterVanish");
        validate_package_invariants(session.package()).expect("valid package");

        // Verify TargetH3 inherited bold was explicitly negated (bold=false), alignment=Both, color=None, highlight=None.
        let hits_auto = find_all(
            &session,
            "Item-One",
            &FindOptions {
                find_format: Some(FindFormatFilter {
                    bold: Some(false),
                    italic: Some(false),
                    underline: Some(false),
                    strike: Some(false),
                    font_family: Some("Calibri".to_owned()),
                    font_size_pt: Some(11.5),
                    color_hex: Some("auto".to_owned()),
                    highlight: Some("none".to_owned()),
                    para_style_id: Some("TargetH3".to_owned()),
                    para_style_ids: None,
                    char_style_id: Some("StrongChar".to_owned()),
                    alignment: Some("both".to_owned()),
                }),
                ..Default::default()
            },
        )
        .expect("find replaced formatting");
        assert_eq!(hits_auto.len(), 1);

        // 4. Empty paragraph style-only search & replace works too.
        let empty_rep = replace_all(
            &mut session,
            "",
            "",
            &FindOptions {
                find_format: Some(FindFormatFilter {
                    para_style_id: Some("EmptyH2".to_owned()),
                    ..Default::default()
                }),
                replace_format: Some(ReplaceFormatSpec {
                    para_style_id: Some("TargetH3".to_owned()),
                    ..Default::default()
                }),
                ..Default::default()
            },
        )
        .expect("empty para style replace");
        assert_eq!(empty_rep.replaced_count, 1);

        // 5. Validation rejects malformed criteria cleanly.
        assert!(
            FindFormatFilter {
                font_size_pt: Some(0.0),
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            FindFormatFilter {
                color_hex: Some("XYZ".to_owned()),
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            ReplaceFormatSpec {
                highlight: Some("neon".to_owned()),
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            ReplaceFormatSpec {
                alignment: Some("diagonal".to_owned()),
                ..Default::default()
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn find_replace_all_stories_and_comments_protection_work_atomically() {
        use rocx_contracts::{FindMatchMode, FindScope};
        use rocx_store::{
            DocumentProtectionEdit, LifecycleOp, NoteKind, StoreRejection, list_comments,
            validate_package_invariants,
        };

        let doc_xml = format!(
            r#"<w:document xmlns:w="{}" xmlns:r="{}">
              <w:body>
                <w:p><w:r><w:t>Body key here</w:t></w:r></w:p>
                <w:sectPr><w:headerReference w:type="default" r:id="rId3"/><w:footerReference w:type="default" r:id="rId4"/></w:sectPr>
              </w:body>
            </w:document>"#,
            rocx_store::WML_NS,
            rocx_store::OPC_RELS_NS
        );
        let hdr_xml = format!(
            r#"<w:hdr xmlns:w="{}"><w:p><w:r><w:t>Header key here</w:t></w:r></w:p></w:hdr>"#,
            rocx_store::WML_NS
        );
        let ftr_xml = format!(
            r#"<w:ftr xmlns:w="{}"><w:p><w:r><w:t>Footer key here</w:t></w:r></w:p></w:ftr>"#,
            rocx_store::WML_NS
        );
        let ct = format!(
            r#"<Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/styles.xml" ContentType="{}"/><Override PartName="/word/settings.xml" ContentType="{}"/><Override PartName="/word/header1.xml" ContentType="{}"/><Override PartName="/word/footer1.xml" ContentType="{}"/></Types>"#,
            rocx_store::OPC_CONTENT_TYPES_NS,
            rocx_store::CONTENT_TYPE_RELS,
            rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
            rocx_store::CONTENT_TYPE_STYLES,
            rocx_store::CONTENT_TYPE_SETTINGS,
            rocx_store::CONTENT_TYPE_HEADER,
            rocx_store::CONTENT_TYPE_FOOTER
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_OFFICE_DOCUMENT
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="styles.xml"/><Relationship Id="rId2" Type="{}" Target="settings.xml"/><Relationship Id="rId3" Type="{}" Target="header1.xml"/><Relationship Id="rId4" Type="{}" Target="footer1.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_STYLES,
            rocx_store::REL_TYPE_SETTINGS,
            rocx_store::REL_TYPE_HEADER,
            rocx_store::REL_TYPE_FOOTER
        );
        let bytes = rocx_store::write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/header1.xml".to_owned(), hdr_xml.as_bytes()),
            ("word/footer1.xml".to_owned(), ftr_xml.as_bytes()),
            (
                "word/styles.xml".to_owned(),
                format!(r#"<w:styles xmlns:w="{}"/>"#, rocx_store::WML_NS).as_bytes(),
            ),
            (
                "word/settings.xml".to_owned(),
                format!(r#"<w:settings xmlns:w="{}"/>"#, rocx_store::WML_NS).as_bytes(),
            ),
        ])
        .expect("zip");
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &rocx_contracts::ResourceLimits::DEFAULT)
            .expect("pkg");
        let mut session =
            EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
        let p0 = para_ids(&session)[0];
        session
            .apply_lifecycle_op(
                &LifecycleOp::InsertNote {
                    note_kind: NoteKind::Footnote,
                    paragraph_id: p0,
                    offset: 4,
                    text: "Footnote key".to_owned(),
                },
                TransactionOptions::interactive(),
            )
            .expect("insert footnote");
        session
            .apply_lifecycle_op(
                &LifecycleOp::InsertNote {
                    note_kind: NoteKind::Endnote,
                    paragraph_id: p0,
                    offset: 4,
                    text: "Endnote key".to_owned(),
                },
                TransactionOptions::interactive(),
            )
            .expect("insert endnote");
        session
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::CreateComment {
                    comment_id: "1".to_owned(),
                    para_id: "00000020".to_owned(),
                    author: "Alice".to_owned(),
                    initials: "AL".to_owned(),
                    date: "2026-11-26T00:00:00Z".to_owned(),
                    text: "Comment key line1\nComment key line2".to_owned(),
                    anchor_paragraph_id: p0,
                    start: 0,
                    end: 4,
                }],
                TransactionOptions::interactive(),
            )
            .expect("create multiline comment");

        // AllStories finds Body + Header + Footer + Footnote + Endnote (5 hits, excluding comments).
        let all_stories_opts = FindOptions {
            scope: FindScope::AllStories,
            whole_word: true,
            ..Default::default()
        };
        let story_hits = find_all(&session, "key", &all_stories_opts).expect("find all stories");
        assert_eq!(story_hits.len(), 5);

        let all_report = replace_all(&mut session, "key", "VAL", &all_stories_opts)
            .expect("replace all stories");
        assert_eq!(all_report.replaced_count, 5);
        validate_package_invariants(session.package()).expect("valid package");
        assert!(session.undo().is_some());
        assert_eq!(
            find_all(&session, "key", &all_stories_opts)
                .expect("after undo")
                .len(),
            5
        );

        // Comments-only protection allows FindScope::Comments replacement, while rejecting story scopes.
        session
            .apply_lifecycle_op(
                &LifecycleOp::SetDocumentProtection {
                    edit: DocumentProtectionEdit::Comments,
                    enforced: true,
                    formatting_restrictions: None,
                },
                TransactionOptions::interactive(),
            )
            .expect("enable comments protection");
        assert!(matches!(
            replace_all(&mut session, "key", "VAL", &all_stories_opts),
            Err(CommandError::Rejected(StoreRejection::DocumentProtected))
        ));
        assert!(matches!(
            replace_all(
                &mut session,
                "key",
                "VAL",
                &FindOptions {
                    scope: FindScope::DocumentAndComments,
                    ..Default::default()
                }
            ),
            Err(CommandError::Rejected(StoreRejection::DocumentProtected))
        ));

        let comment_opts = FindOptions {
            scope: FindScope::Comments,
            match_mode: FindMatchMode::Regex,
            ..Default::default()
        };
        let c_next = find_next(&session, "key", &comment_opts)
            .expect("find_next comment")
            .expect("comment hit");
        assert_eq!(c_next.comment_id.as_deref(), Some("1"));

        let c_rep = replace_all(&mut session, r"(key)", "$1-OK", &comment_opts)
            .expect("comments protection allows comment edit");
        assert_eq!(c_rep.replaced_count, 2);
        assert_eq!(
            list_comments(session.package())[0].text,
            "Comment key-OK line1\nComment key-OK line2"
        );
    }

    #[test]
    fn find_next_and_replace_match_document_and_comments_track_active_comment_and_wrap() {
        use rocx_contracts::FindScope;
        use rocx_store::{list_comments, validate_package_invariants};

        use super::ReplaceFormatSpec;

        let mut session = blank_session();
        let p0 = para_ids(&session)[0];
        let main_part_id = session.package().main_part_id().clone();
        session
            .transact_story(
                StoryScope::Body,
                vec![
                    TreeDocOp::InsertText {
                        paragraph_id: p0,
                        offset: 0,
                        text: "alpha one alpha two".to_owned(),
                    },
                    TreeDocOp::CreateComment {
                        comment_id: "1".to_owned(),
                        para_id: "00000040".to_owned(),
                        author: "Alice".to_owned(),
                        initials: "AL".to_owned(),
                        date: "2026-11-26T00:00:00Z".to_owned(),
                        text: "Comment alpha one".to_owned(),
                        anchor_paragraph_id: p0,
                        start: 0,
                        end: 5,
                    },
                    TreeDocOp::CreateComment {
                        comment_id: "2".to_owned(),
                        para_id: "00000041".to_owned(),
                        author: "Bob".to_owned(),
                        initials: "BB".to_owned(),
                        date: "2026-11-26T00:01:00Z".to_owned(),
                        text: "Comment alpha two".to_owned(),
                        anchor_paragraph_id: p0,
                        start: 10,
                        end: 15,
                    },
                ],
                TransactionOptions::interactive(),
            )
            .expect("setup body and two comments");

        let opts_wrap = FindOptions {
            scope: FindScope::DocumentAndComments,
            wrap: true,
            ..Default::default()
        };
        let opts_no_wrap = FindOptions {
            scope: FindScope::DocumentAndComments,
            wrap: false,
            ..Default::default()
        };

        // Simulate cursor at start of body with a stale active_comment_id; after selecting first
        // story match, active_comment_id is cleared and stepping walks story -> comment 1 -> comment 2 -> wrap.
        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id: main_part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
            ))
            .expect("caret at 0");
        let h0 = find_next(&session, "alpha", &opts_wrap)
            .expect("find h0")
            .expect("story hit 0");
        assert!(h0.comment_id.is_none());
        assert_eq!(h0.start_utf16, 0);

        // Advance past story hit 0 -> story hit 1 -> comment 1 -> comment 2.
        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id: main_part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 15,
                },
            ))
            .expect("caret past story hits");
        let c1 = find_next(&session, "alpha", &opts_wrap)
            .expect("find c1")
            .expect("comment 1 hit");
        assert_eq!(c1.comment_id.as_deref(), Some("1"));

        session.set_active_comment_id(Some("1".to_owned()));
        let c2 = find_next(&session, "alpha", &opts_wrap)
            .expect("find c2")
            .expect("comment 2 hit");
        assert_eq!(c2.comment_id.as_deref(), Some("2"));

        // At last comment, wrap: false returns None while wrap: true wraps back to story hit 0!
        session.set_active_comment_id(Some("2".to_owned()));
        assert!(
            find_next(&session, "alpha", &opts_no_wrap)
                .expect("find_next no wrap at end")
                .is_none()
        );
        let wrapped = find_next(&session, "alpha", &opts_wrap)
            .expect("find_next wrap")
            .expect("wraps to story hit 0");
        assert!(wrapped.comment_id.is_none());
        assert_eq!(wrapped.start_utf16, 0);

        // replace_match under DocumentAndComments replaces the active comment match cleanly!
        session.set_active_comment_id(Some("1".to_owned()));
        let replaced_c1 = replace_match(&mut session, "alpha", "omega", &opts_wrap)
            .expect("replace active comment in DocumentAndComments")
            .expect("replaced comment 1");
        assert_eq!(replaced_c1.comment_id.as_deref(), Some("1"));
        assert_eq!(
            list_comments(session.package())[0].text,
            "Comment omega one"
        );
        assert_eq!(para_text(&session, 0), "alpha one alpha two");

        // Format-only replace_match skips active comment (unformattable) and formats story hit instead.
        let fmt_only_opts = FindOptions {
            scope: FindScope::DocumentAndComments,
            replace_format: Some(ReplaceFormatSpec {
                bold: Some(true),
                ..Default::default()
            }),
            ..Default::default()
        };
        session.set_active_comment_id(Some("2".to_owned()));
        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id: main_part_id,
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
            ))
            .expect("caret at 0");
        let fmt_hit = replace_match(&mut session, "alpha", "", &fmt_only_opts)
            .expect("format-only skips comment")
            .expect("formats story match");
        assert!(fmt_hit.comment_id.is_none());
        assert!(session.active_comment_id().is_none());
        validate_package_invariants(session.package()).expect("valid package");
    }

    #[test]
    fn whole_run_find_replace_preserves_base_run_formatting_and_overlays_partial_format() {
        use rocx_contracts::{FontVariationCoord, OpenTypeLigatures};
        use rocx_store::{
            MC_NS, OoxmlNode, ROCX_EXT_NS, W14_NS, WML_NS, ops::find_element_in_part,
            read_rpr_opentype, read_rpr_variations, validate_package_invariants,
        };

        use super::{ReplaceFormatSpec, extract_run_elem_d8_props};

        let build_session = |doc_xml: &str, settings_xml: &str| -> EditorSession {
            let ct = format!(
                r#"<Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/settings.xml" ContentType="{}"/></Types>"#,
                rocx_store::OPC_CONTENT_TYPES_NS,
                rocx_store::CONTENT_TYPE_RELS,
                rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
                rocx_store::CONTENT_TYPE_SETTINGS
            );
            let root_rels = format!(
                r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
                rocx_store::OPC_RELS_NS,
                rocx_store::REL_TYPE_OFFICE_DOCUMENT
            );
            let doc_rels = format!(
                r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="settings.xml"/></Relationships>"#,
                rocx_store::OPC_RELS_NS,
                rocx_store::REL_TYPE_SETTINGS
            );
            let bytes = rocx_store::write_zip_deterministic(&[
                ("[Content_Types].xml".to_owned(), ct.as_bytes()),
                ("_rels/.rels".to_owned(), root_rels.as_bytes()),
                (
                    "word/_rels/document.xml.rels".to_owned(),
                    doc_rels.as_bytes(),
                ),
                ("word/document.xml".to_owned(), doc_xml.as_bytes()),
                ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
            ])
            .expect("zip");
            let (pkg, _) =
                OoxmlPackage::from_bytes(&bytes, &rocx_contracts::ResourceLimits::DEFAULT)
                    .expect("pkg");
            EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session")
        };

        // 1. Whole-run replacement with replace_format: None preserves bold, color, Georgia, OpenType, and variations.
        let doc1 = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:w14="{W14_NS}" xmlns:rocx="{ROCX_EXT_NS}" mc:Ignorable="w14 rocx">
  <w:body>
    <w:p>
      <w:r><w:t xml:space="preserve">Prefix </w:t></w:r>
      <w:r>
        <w:rPr>
          <w:rFonts w:ascii="Georgia" w:hAnsi="Georgia" w:cs="Georgia"/>
          <w:b/>
          <w:color w:val="FF0000"/>
          <w14:ligatures w14:val="standard"/>
          <rocx:fontVars><rocx:axis tag="wght" val="650"/></rocx:fontVars>
        </w:rPr>
        <w:t>TODO</w:t>
      </w:r>
    </w:p>
  </w:body>
</w:document>"#
        );
        let settings_plain = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let mut s1 = build_session(&doc1, &settings_plain);
        replace_match(&mut s1, "TODO", "DONE", &FindOptions::default())
            .expect("replace TODO")
            .expect("matched TODO");
        assert_eq!(para_text(&s1, 0), "Prefix DONE");
        let p0 = para_ids(&s1)[0];
        let p0_el = find_element_in_part(s1.package().main_part(), p0).unwrap();
        let done_run = p0_el
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .rfind(|e| e.is_wml("r"))
            .unwrap();
        let done_rpr = done_run
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("rPr"))
            .expect("DONE run must preserve rPr");
        let d8 = extract_run_elem_d8_props(done_run);
        assert!(
            d8.iter().any(|p| p.local_name == "b"),
            "missing bold: {d8:?}"
        );
        assert!(
            d8.iter().any(|p| p.local_name == "color"
                && p.attributes
                    .iter()
                    .any(|(k, v)| k == "val" && v == "FF0000")),
            "missing FF0000 color: {d8:?}"
        );
        assert!(
            d8.iter().any(|p| p.local_name == "rFonts"
                && p.attributes
                    .iter()
                    .any(|(k, v)| k == "ascii" && v == "Georgia")),
            "missing Georgia rFonts: {d8:?}"
        );
        assert_eq!(
            read_rpr_opentype(done_rpr).ligatures,
            Some(OpenTypeLigatures::Standard)
        );
        assert_eq!(
            read_rpr_variations(done_rpr),
            vec![FontVariationCoord::new(*b"wght", 650.0).unwrap()]
        );
        validate_package_invariants(s1.package()).expect("valid pkg 1");

        // 2. Partial replaceFormat adds italic while keeping bold and FF0000, and bold: Some(false) clears bold while keeping color.
        let doc2 = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}">
  <w:body>
    <w:p>
      <w:r><w:t xml:space="preserve">Prefix </w:t></w:r>
      <w:r><w:rPr><w:b/><w:color w:val="FF0000"/></w:rPr><w:t>TODO</w:t></w:r>
    </w:p>
  </w:body>
</w:document>"#
        );
        let mut s2 = build_session(&doc2, &settings_plain);
        replace_match(
            &mut s2,
            "TODO",
            "DONE",
            &FindOptions {
                replace_format: Some(ReplaceFormatSpec {
                    italic: Some(true),
                    ..Default::default()
                }),
                ..Default::default()
            },
        )
        .expect("partial replace")
        .expect("matched TODO");
        let p2_el = find_element_in_part(s2.package().main_part(), para_ids(&s2)[0]).unwrap();
        let r2 = p2_el
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .rfind(|e| e.is_wml("r"))
            .unwrap();
        let d8_2 = extract_run_elem_d8_props(r2);
        assert!(
            d8_2.iter().any(|p| p.local_name == "b"),
            "missing bold: {d8_2:?}"
        );
        assert!(
            d8_2.iter().any(|p| p.local_name == "i"),
            "missing italic: {d8_2:?}"
        );
        assert!(
            d8_2.iter().any(|p| p.local_name == "color"
                && p.attributes
                    .iter()
                    .any(|(k, v)| k == "val" && v == "FF0000")),
            "missing color: {d8_2:?}"
        );

        replace_match(
            &mut s2,
            "DONE",
            "FINAL",
            &FindOptions {
                replace_format: Some(ReplaceFormatSpec {
                    bold: Some(false),
                    ..Default::default()
                }),
                ..Default::default()
            },
        )
        .expect("clear bold replace")
        .expect("matched DONE");
        let p2_after = find_element_in_part(s2.package().main_part(), para_ids(&s2)[0]).unwrap();
        let r2_after = p2_after
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .rfind(|e| e.is_wml("r"))
            .unwrap();
        let d8_2_after = extract_run_elem_d8_props(r2_after);
        assert!(
            !d8_2_after.iter().any(|p| p.local_name == "b"),
            "bold should be cleared: {d8_2_after:?}"
        );
        assert!(d8_2_after.iter().any(|p| p.local_name == "i"));
        assert!(d8_2_after.iter().any(|p| p.local_name == "color"));
        validate_package_invariants(s2.package()).expect("valid pkg 2");

        // 3. Tracked whole-run replacement preserves bold and color on <w:ins><w:r>.
        let settings_tracked =
            format!(r#"<w:settings xmlns:w="{WML_NS}"><w:trackRevisions/></w:settings>"#);
        let mut s3 = build_session(&doc2, &settings_tracked);
        replace_match(&mut s3, "TODO", "DONE", &FindOptions::default())
            .expect("tracked replace")
            .expect("matched TODO tracked");
        let p3_el = find_element_in_part(s3.package().main_part(), para_ids(&s3)[0]).unwrap();
        let ins_run = p3_el
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.is_wml("ins"))
            .flat_map(|ins| ins.children.iter().filter_map(OoxmlNode::as_element))
            .find(|e| e.is_wml("r"))
            .expect("inserted run under w:ins");
        let d8_3 = extract_run_elem_d8_props(ins_run);
        assert!(
            d8_3.iter().any(|p| p.local_name == "b"),
            "tracked <w:ins> missing bold: {d8_3:?}"
        );
        assert!(
            d8_3.iter().any(|p| p.local_name == "color"
                && p.attributes
                    .iter()
                    .any(|(k, v)| k == "val" && v == "FF0000")),
            "tracked <w:ins> missing FF0000 color: {d8_3:?}"
        );
        validate_package_invariants(s3.package()).expect("valid pkg 3");
    }

    #[test]
    fn find_format_filter_supports_multiple_para_style_ids_and_validates_bounds() {
        let mut s = blank_session();
        for (id, name) in [("Heading1", "Heading 1"), ("Heading2", "Heading 2")] {
            s.execute_command(crate::commands::CommandRequest::new(
                rocx_contracts::CommandId::new("style.create").unwrap(),
                serde_json::json!({
                    "styleId": id,
                    "name": name,
                    "type": "paragraph",
                    "basedOn": "Normal",
                    "next": "Normal"
                }),
            ))
            .unwrap();
        }
        s.execute_command(crate::commands::CommandRequest::new(
            rocx_contracts::CommandId::new("style.apply").unwrap(),
            serde_json::json!({ "styleId": "Heading1" }),
        ))
        .unwrap();
        s.execute_command(crate::commands::CommandRequest::new(
            rocx_contracts::CommandId::new("edit.insertText").unwrap(),
            serde_json::json!({ "text": "Item A" }),
        ))
        .unwrap();
        s.execute_command(crate::commands::CommandRequest::new(
            rocx_contracts::CommandId::new("edit.splitParagraph").unwrap(),
            serde_json::json!({ "tailStyleId": "Normal" }),
        ))
        .unwrap();
        s.execute_command(crate::commands::CommandRequest::new(
            rocx_contracts::CommandId::new("edit.insertText").unwrap(),
            serde_json::json!({ "text": "Item B" }),
        ))
        .unwrap();
        s.execute_command(crate::commands::CommandRequest::new(
            rocx_contracts::CommandId::new("edit.splitParagraph").unwrap(),
            serde_json::json!({ "tailStyleId": "Heading2" }),
        ))
        .unwrap();
        s.execute_command(crate::commands::CommandRequest::new(
            rocx_contracts::CommandId::new("edit.insertText").unwrap(),
            serde_json::json!({ "text": "Item C" }),
        ))
        .unwrap();

        let multi_opts = FindOptions {
            find_format: Some(super::FindFormatFilter {
                para_style_ids: Some(vec!["Heading1".to_owned(), "Heading2".to_owned()]),
                ..Default::default()
            }),
            ..Default::default()
        };
        let hits = find_all(&s, "Item", &multi_opts).expect("multi-style scan");
        assert_eq!(hits.len(), 2);
        assert_ne!(hits[0].paragraph_id, hits[1].paragraph_id);

        let empty_vec_filter = super::FindFormatFilter {
            para_style_ids: Some(Vec::new()),
            ..Default::default()
        };
        assert!(empty_vec_filter.is_empty());

        let too_many = super::FindFormatFilter {
            para_style_ids: Some((0..=128).map(|i| format!("Style{i}")).collect()),
            ..Default::default()
        };
        assert!(too_many.validate().is_err());
    }
}
