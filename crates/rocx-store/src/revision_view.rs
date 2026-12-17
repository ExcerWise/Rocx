use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rocx_contracts::{
    EngineError, MarkupFilter, MarkupViewMode, PartId, ProtectionPasswordTuple,
    ProtectionPasswordVerifier, RevisionKind, SecretCredential, sanitize_hyperlink_url,
};
use serde::{Deserialize, Serialize};

use crate::errors::StoreError;
use crate::namespaces::{W16CEX_NS, W16CID_NS, W16SE_NS, XmlNamespace};
use crate::opc::{
    CONTENT_TYPE_COMMENTS, REL_TYPE_COMMENTS, REL_TYPE_COMMENTS_EXTENDED,
    REL_TYPE_COMMENTS_EXTENSIBLE, REL_TYPE_COMMENTS_IDS, REL_TYPE_HYPERLINK, REL_TYPE_NUMBERING,
    REL_TYPE_SETTINGS, TargetMode,
};
use crate::opc_names::{part_name_key, resolve_internal_target};
use crate::package::OoxmlPackage;
use crate::tree::{NodeKind, OoxmlElement, OoxmlNode, OoxmlPart};

const MAX_INLINE_DEPTH: usize = 32;
const MAX_COMMENT_SCAN_PARTS: usize = 512;
const MAX_COMMENT_SCAN_VISITED: usize = 50_000;
const MAX_COMMENT_PARAS: usize = 1_024;
const MAX_COMMENT_SPANS: usize = 4_096;
const MAX_COMMENT_REACTIONS: usize = 1_024;
const MAX_VALID_PARA_ID: u32 = 0x7FFF_FFFE;

const PASSWORD_ATTRIBUTES: &[&str] = &[
    "hash",
    "salt",
    "algorithmName",
    "hashValue",
    "saltValue",
    "spinCount",
    "cryptProviderType",
    "cryptAlgorithmClass",
    "cryptAlgorithmType",
    "cryptAlgorithmSid",
    "cryptSpinCount",
    "cryptProvider",
    "algIdExt",
    "algIdExtSource",
    "cryptProviderTypeExt",
    "cryptProviderTypeExtSource",
];

/// Document tracking settings read from `word/settings.xml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct TrackingSettings {
    /// `<w:trackRevisions/>` active flag.
    pub track_revisions: bool,
    /// `<w:documentProtection w:edit="trackedChanges" w:enforcement="1"/>`.
    pub restricted_to_tracked_changes: bool,
    /// `<w:documentProtection w:edit="forms" w:enforcement="1"/>`.
    pub restricted_to_forms: bool,
    /// `<w:documentProtection w:edit="readOnly" w:enforcement="1"/>`.
    pub restricted_to_read_only: bool,
    /// `<w:documentProtection w:edit="comments" w:enforcement="1"/>`.
    pub restricted_to_comments: bool,
    /// `<w:doNotTrackMoves/>`.
    pub do_not_track_moves: bool,
    /// `<w:doNotTrackFormatting/>`.
    pub do_not_track_formatting: bool,
}

/// `ST_DocProtect` edit restriction kind from `<w:documentProtection/@w:edit>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum DocumentProtectionEdit {
    /// No protection restriction.
    #[default]
    None,
    /// Document is read-only.
    ReadOnly,
    /// Only comments are allowed.
    Comments,
    /// Only tracked changes are allowed.
    TrackedChanges,
    /// Only form fields / unlocked SDTs may be edited.
    Forms,
}

impl DocumentProtectionEdit {
    fn from_wml(raw: &str) -> Self {
        match raw {
            "readOnly" => Self::ReadOnly,
            "comments" => Self::Comments,
            "trackedChanges" => Self::TrackedChanges,
            "forms" => Self::Forms,
            _ => Self::None,
        }
    }

    /// Returns the OOXML `ST_DocProtect` attribute string for this mode.
    #[must_use]
    pub const fn as_wml_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::ReadOnly => "readOnly",
            Self::Comments => "comments",
            Self::TrackedChanges => "trackedChanges",
            Self::Forms => "forms",
        }
    }
}

/// Document protection state read from `word/settings.xml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct DocumentProtection {
    /// Requested protection mode (`@w:edit`).
    pub edit: DocumentProtectionEdit,
    /// Whether `@w:enforcement` puts the restriction into force.
    pub enforced: bool,
    /// Whether `AG_Password` attributes are present.
    pub password: bool,
}

/// Inline run formatting attributes carried by a [`CommentRichSpan`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CommentRunStyle {
    /// Bold formatting (`<w:b/>`).
    pub bold: bool,
    /// Italic formatting (`<w:i/>`).
    pub italic: bool,
    /// Underline formatting (`<w:u/>`, excluding `w:val="none"`).
    pub underline: bool,
    /// Optional 6-hex uppercase RGB color (`<w:color w:val="..."/>`).
    pub color: Option<String>,
    /// Optional font family (`<w:rFonts w:ascii="..." / w:hAnsi="..."/>`).
    pub font_family: Option<String>,
}

/// One inline text span inside a [`CommentRichParagraph`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CommentRichSpan {
    /// Projected UTF-8 text of this span.
    pub text: String,
    /// Run formatting properties.
    pub style: CommentRunStyle,
    /// Sanitized external hyperlink URL resolved via `word/_rels/comments.xml.rels`, if any.
    pub hyperlink_url: Option<String>,
    /// Internal bookmark anchor (`w:anchor`), if any.
    pub hyperlink_anchor: Option<String>,
}

/// List kind for a comment list paragraph (`<w:numPr>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum CommentListKind {
    /// Unordered bullet list.
    #[default]
    Bullet,
    /// Ordered/numbered list.
    Ordered,
}

/// List marker metadata for a paragraph inside a comment body.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CommentListMarker {
    /// Bullet vs ordered list classification.
    pub kind: CommentListKind,
    /// Zero-based list nesting level (`0..=8`).
    pub ilvl: u8,
    /// Optional `w:numId` string.
    pub num_id: Option<String>,
    /// Display list prefix (for example `"•"` or `"1."`).
    pub marker_text: String,
}

/// One structured paragraph inside a rich comment body.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CommentRichParagraph {
    /// Optional `w14:paraId` attribute on this `<w:p>`.
    pub para_id: Option<String>,
    /// Optional list marker metadata when `<w:pPr>/<w:numPr>` is present.
    pub list: Option<CommentListMarker>,
    /// Ordered formatted inline spans within this paragraph.
    pub spans: Vec<CommentRichSpan>,
}

/// Structured `@mention` reference inside a comment body.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CommentMention {
    /// Display text (for example `"@Alice"`).
    pub display: String,
    /// Optional URI or mailto handle (for example `"mailto:alice@example.com"`).
    pub handle: Option<String>,
    /// Optional target user identifier (`w16se:userId` / email).
    pub user_id: Option<String>,
    /// Zero-based paragraph index inside the comment body.
    pub paragraph_index: usize,
    /// UTF-16 start offset within that paragraph's plain text.
    pub utf16_start: usize,
    /// UTF-16 end offset within that paragraph's plain text.
    pub utf16_end: usize,
}

/// Word modern comment task state (`w16cex` task metadata).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CommentTaskState {
    /// Whether this comment is marked as an actionable task.
    pub is_task: bool,
    /// Whether the task item is marked completed.
    pub done: bool,
    /// Optional task assignee display name.
    pub assignee: Option<String>,
    /// Optional assignee user identifier.
    pub assignee_user_id: Option<String>,
    /// Optional identity provider identifier.
    pub provider_id: Option<String>,
    /// Optional task title/summary.
    pub title: Option<String>,
}

/// One reaction entry attached to a modern comment (`w16cex` / `w16se`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CommentReaction {
    /// Reaction emoji or type token (for example `"👍"` or `"like"`).
    pub reaction_type: String,
    /// Display name of the reacting author.
    pub author: String,
    /// Optional user identifier (`userId`).
    pub user_id: Option<String>,
    /// Optional identity provider identifier (`providerId`).
    pub provider_id: Option<String>,
    /// Optional ISO-8601 UTC timestamp (`dateUtc`).
    pub date_utc: Option<String>,
}

/// Read-only summary of one comment in `word/comments.xml`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CommentSummary {
    /// Comment `w:id`.
    pub id: String,
    /// Author name (`w:author`).
    pub author: String,
    /// Author initials (`w:initials`).
    pub initials: Option<String>,
    /// Authored ISO timestamp (`w:date`).
    pub date: Option<String>,
    /// Projected plain text of the comment body.
    pub text: String,
    /// Uppercased `w14:paraId` of the last paragraph in the comment body.
    pub para_id: Option<String>,
    /// Parent comment `w:id` (`@w16cid:parentId` or `commentsExtended.xml` thread link).
    pub parent_comment_id: Option<String>,
    /// Whether `commentsExtended.xml` marks this thread done (`@w15:done`).
    pub done: bool,
    /// Story part containing the comment anchor markers, if present.
    pub anchored_part: Option<PartId>,
    /// Durable 8-hex comment identifier from `word/commentsIds.xml`, if present.
    pub durable_id: Option<String>,
    /// Structured multi-paragraph rich body content.
    pub rich_paragraphs: Vec<CommentRichParagraph>,
    /// Structured `@mention` spans detected in the comment body/metadata.
    pub mentions: Vec<CommentMention>,
    /// Modern comment task state from `word/commentsExtensible.xml`, if any.
    pub task: Option<CommentTaskState>,
    /// Modern comment reactions from `word/commentsExtensible.xml`.
    pub reactions: Vec<CommentReaction>,
}

mod scan_revision_span;
use self::scan_revision_span::{
    attr_by_local, comments_part_of, find_comment_sidecar_part, find_related_part,
    is_cell_or_numbering_revision, is_custom_xml_range_marker, is_custom_xml_range_start,
    is_mention_element, is_property_container, is_property_revision_element,
    is_skipped_in_final_text, is_transparent_generic_inline,
};
pub use self::scan_revision_span::{
    is_section_forms_protected, paragraph_has_revision_markup, paragraph_touches_revision_span,
    project_final_paragraph_text, read_document_protection, read_document_protection_from_element,
    read_document_protection_password, read_document_protection_password_from_element,
    read_document_protection_with_verifier, read_section_form_protection, read_tracking_settings,
    read_tracking_settings_from_element, read_write_protection_password,
    verify_document_protection_password, verify_write_protection_password,
};

mod comment_numbering_defs;
use self::comment_numbering_defs::{
    collect_comment_anchor_parts, extract_comment_rich_body, read_comment_numbering_defs,
    read_comments_extended, read_comments_extensible, read_comments_ids, record_mention_if_absent,
    resolve_comment_hyperlinks,
};

mod list_comments;
pub use self::list_comments::{
    allocate_next_revision_id, allocate_unique_para_id, list_comments,
    project_paragraph_for_markup_mode,
};
use self::list_comments::{cell_author_owned, find_tc_pr_child, rev_author_visible};

#[derive(Debug, Clone)]
struct CommentExtThread {
    parent_para_id: Option<String>,
    done: bool,
}

#[derive(Debug, Clone, Default)]
struct CommentExtensibleData {
    task: Option<CommentTaskState>,
    reactions: Vec<CommentReaction>,
    mentions: Vec<CommentMention>,
}

type CommentNumberingLevelMap = BTreeMap<String, BTreeMap<u8, (CommentListKind, String)>>;

#[derive(Clone)]
struct InlineExtractState<'a> {
    style: CommentRunStyle,
    hyperlink_url: Option<String>,
    hyperlink_anchor: Option<String>,
    paragraph_index: usize,
    hyperlink_map: &'a BTreeMap<String, String>,
}

struct RichParagraphOut {
    spans: Vec<CommentRichSpan>,
    mentions: Vec<CommentMention>,
    utf16_cursor: usize,
}

impl RichParagraphOut {
    fn push_span_text(&mut self, text: &str, state: &InlineExtractState<'_>) {
        if text.is_empty() || self.spans.len() >= MAX_COMMENT_SPANS {
            return;
        }
        self.utf16_cursor = self
            .utf16_cursor
            .saturating_add(text.encode_utf16().count());
        if let Some(prev) = self.spans.last_mut()
            && prev.style == state.style
            && prev.hyperlink_url == state.hyperlink_url
            && prev.hyperlink_anchor == state.hyperlink_anchor
        {
            prev.text.push_str(text);
            return;
        }
        self.spans.push(CommentRichSpan {
            text: text.to_owned(),
            style: state.style.clone(),
            hyperlink_url: state.hyperlink_url.clone(),
            hyperlink_anchor: state.hyperlink_anchor.clone(),
        });
    }
}

/// One projected UTF-16 span within a paragraph for a [`MarkupViewMode`] and [`MarkupFilter`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkupProjectedSpan {
    /// Start offset in UTF-16 code units within [`MarkupParagraphProjection::text`].
    pub utf16_start: usize,
    /// End offset in UTF-16 code units within [`MarkupParagraphProjection::text`].
    pub utf16_end: usize,
    /// Revision `w:id` when this span renders a tracked change in markup view.
    pub revision_id: Option<String>,
    /// Revision author when this span renders a tracked change in markup view.
    pub author: Option<String>,
    /// Revision kind when this span renders a tracked change in markup view.
    pub kind: Option<RevisionKind>,
    /// Active comment `w:id` values whose range encloses this span.
    pub comment_ids: Vec<String>,
}

/// Paragraph text and span attribution projected under a [`MarkupViewMode`] and [`MarkupFilter`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkupParagraphProjection {
    /// Projected paragraph text for the selected markup mode.
    pub text: String,
    /// UTF-16 spans annotating active revisions and comments inside `text`.
    pub spans: Vec<MarkupProjectedSpan>,
    /// `true` when the paragraph carries visible revision markup or a visible change bar signal.
    pub has_changes: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ActiveRevisionMark {
    revision_id: Option<String>,
    author: Option<String>,
    kind: RevisionKind,
}

struct ProjectionState<'a> {
    mode: MarkupViewMode,
    filter: &'a MarkupFilter,
    text: String,
    utf16_cursor: usize,
    spans: Vec<MarkupProjectedSpan>,
    has_changes: bool,
    active_comments: Vec<String>,
}

impl<'a> ProjectionState<'a> {
    fn new(mode: MarkupViewMode, filter: &'a MarkupFilter) -> Self {
        Self {
            mode,
            filter,
            text: String::new(),
            utf16_cursor: 0,
            spans: Vec::new(),
            has_changes: false,
            active_comments: Vec::new(),
        }
    }

    fn current_comment_ids(&self) -> Vec<String> {
        if self.filter.show_comments {
            self.active_comments.clone()
        } else {
            Vec::new()
        }
    }

    fn push_text(&mut self, segment: &str, active_rev: Option<&ActiveRevisionMark>) {
        let utf16_len = segment.encode_utf16().count();
        if utf16_len == 0 {
            return;
        }
        let start = self.utf16_cursor;
        let end = start.saturating_add(utf16_len);
        self.utf16_cursor = end;
        self.text.push_str(segment);

        let (revision_id, author, kind) = if let Some(rev) = active_rev {
            (rev.revision_id.clone(), rev.author.clone(), Some(rev.kind))
        } else {
            (None, None, None)
        };
        let comment_ids = self.current_comment_ids();
        if let Some(prev) = self.spans.last_mut()
            && prev.utf16_end == start
            && prev.revision_id == revision_id
            && prev.author == author
            && prev.kind == kind
            && prev.comment_ids == comment_ids
        {
            prev.utf16_end = end;
        } else {
            self.spans.push(MarkupProjectedSpan {
                utf16_start: start,
                utf16_end: end,
                revision_id,
                author,
                kind,
                comment_ids,
            });
        }
    }

    fn push_char(&mut self, ch: char, active_rev: Option<&ActiveRevisionMark>) {
        let mut buf = [0u8; 4];
        let encoded = ch.encode_utf8(&mut buf);
        self.push_text(encoded, active_rev);
    }

    fn handle_comment_marker(&mut self, elem: &OoxmlElement) {
        if !self.filter.show_comments {
            return;
        }
        let Some(id) = elem.wml_attr("id") else {
            return;
        };
        if elem.kind == NodeKind::CommentRangeStart
            || (elem.kind == NodeKind::Generic && elem.is_wml("commentRangeStart"))
        {
            if !self.active_comments.iter().any(|existing| existing == id) {
                self.active_comments.push(id.to_owned());
            }
        } else if (elem.kind == NodeKind::CommentRangeEnd
            || (elem.kind == NodeKind::Generic && elem.is_wml("commentRangeEnd")))
            && let Some(pos) = self
                .active_comments
                .iter()
                .position(|existing| existing == id)
        {
            self.active_comments.remove(pos);
        }
    }
}

/// Projected visibility and revision metadata for a table cell `<w:tc>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableCellMarkupProjection {
    /// Whether the cell should be rendered in the active markup mode.
    pub include_cell: bool,
    /// Active structural cell revision kind when rendered in `AllMarkup`.
    pub revision_kind: Option<RevisionKind>,
    /// Author associated with `revision_kind`.
    pub revision_author: Option<String>,
    /// Whether `w:delText` inside paragraphs of this cell should be shown.
    pub allow_del_text: bool,
    /// Author for change-bar emission when visible in `AllMarkup` or `SimpleMarkup`.
    pub change_bar_author: Option<String>,
    /// Whether `Original` mode restores `w:vMergeOrig` from `w:cellMerge`.
    pub use_vmerge_orig: bool,
    /// Original vertical-merge attribute (`Some("rest")`, `Some("cont")`, or `None`).
    pub vmerge_orig: Option<String>,
}

fn project_cell_all_markup(
    cell_del: Option<&OoxmlElement>,
    cell_ins: Option<&OoxmlElement>,
    cell_merge: Option<&OoxmlElement>,
    filter: &MarkupFilter,
) -> TableCellMarkupProjection {
    if let Some(del_el) = cell_del {
        if !filter.show_insertions_deletions || !rev_author_visible(del_el, filter) {
            return TableCellMarkupProjection {
                include_cell: false,
                revision_kind: None,
                revision_author: None,
                allow_del_text: false,
                change_bar_author: None,
                use_vmerge_orig: false,
                vmerge_orig: None,
            };
        }
        let author = cell_author_owned(del_el);
        return TableCellMarkupProjection {
            include_cell: true,
            revision_kind: Some(RevisionKind::TableCellDelete),
            revision_author: (!author.is_empty()).then(|| author.clone()),
            allow_del_text: true,
            change_bar_author: Some(author),
            use_vmerge_orig: false,
            vmerge_orig: None,
        };
    }
    let active = cell_ins
        .map(|el| (RevisionKind::TableCellInsert, el))
        .or_else(|| cell_merge.map(|el| (RevisionKind::TableCellMerge, el)));
    if let Some((kind, el)) = active
        && filter.show_insertions_deletions
        && rev_author_visible(el, filter)
    {
        let author = cell_author_owned(el);
        return TableCellMarkupProjection {
            include_cell: true,
            revision_kind: Some(kind),
            revision_author: (!author.is_empty()).then(|| author.clone()),
            allow_del_text: false,
            change_bar_author: Some(author),
            use_vmerge_orig: false,
            vmerge_orig: None,
        };
    }
    TableCellMarkupProjection {
        include_cell: true,
        revision_kind: None,
        revision_author: None,
        allow_del_text: false,
        change_bar_author: None,
        use_vmerge_orig: false,
        vmerge_orig: None,
    }
}

/// Projects structural table-cell revision state (`w:cellIns`, `w:cellDel`, `w:cellMerge`)
/// for `mode` and `filter`.
#[must_use]
pub fn project_table_cell_for_markup_mode(
    tc_pr: Option<&OoxmlElement>,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
) -> TableCellMarkupProjection {
    let cell_del = find_tc_pr_child(tc_pr, "cellDel");
    let cell_ins = find_tc_pr_child(tc_pr, "cellIns");
    let cell_merge = find_tc_pr_child(tc_pr, "cellMerge");
    match mode {
        MarkupViewMode::NoMarkup => TableCellMarkupProjection {
            include_cell: cell_del.is_none(),
            revision_kind: None,
            revision_author: None,
            allow_del_text: false,
            change_bar_author: None,
            use_vmerge_orig: false,
            vmerge_orig: None,
        },
        MarkupViewMode::Original => TableCellMarkupProjection {
            include_cell: cell_ins.is_none(),
            revision_kind: None,
            revision_author: None,
            allow_del_text: cell_del.is_some(),
            change_bar_author: None,
            use_vmerge_orig: cell_merge.is_some(),
            vmerge_orig: cell_merge.and_then(|el| {
                el.wml_attr("vMergeOrig")
                    .or_else(|| el.attr(&XmlNamespace::None, "vMergeOrig"))
                    .map(str::to_owned)
            }),
        },
        MarkupViewMode::SimpleMarkup => {
            let change_bar_author = [cell_del, cell_ins, cell_merge]
                .into_iter()
                .flatten()
                .find(|el| filter.show_insertions_deletions && rev_author_visible(el, filter))
                .map(cell_author_owned);
            TableCellMarkupProjection {
                include_cell: cell_del.is_none(),
                revision_kind: None,
                revision_author: None,
                allow_del_text: false,
                change_bar_author,
                use_vmerge_orig: false,
                vmerge_orig: None,
            }
        }
        MarkupViewMode::AllMarkup => {
            project_cell_all_markup(cell_del, cell_ins, cell_merge, filter)
        }
    }
}

#[cfg(test)]
mod tests;
