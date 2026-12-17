//! Comments and Reviewing side panes for tracked-change triage and threaded comments.

use std::collections::BTreeMap;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use rocx_commands::{CommandRequest, DocumentSelection, EditorSession, slot_state};
use rocx_contracts::{
    AuthorColorIndex, CommandId, EngineError, MarkupFilter, NodeId, PartId, RevisionChangeId,
    RevisionKind,
};
use rocx_i18n::{Catalog, catalog};
use rocx_layout::{CaretPosition, DocumentLayout};
use rocx_paint_ir::author_markup_color;
use rocx_review::{ChangeAtom, ChangeGroup, CommentService, CommentThread, RevisionInventory};
use rocx_store::ops::find_element_in_part;
use rocx_store::{
    NodeKind, NoteKind, OoxmlElement, OoxmlPackage, OoxmlPart, REL_TYPE_COMMENTS,
    REL_TYPE_ENDNOTES, REL_TYPE_FOOTER, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER, StoryScope,
    TargetMode, part_name_key,
};
use serde_json::json;

use crate::state::{ActivePanel, DocumentWindowState};
use crate::ui::ribbon::{SidePaneLogicalDividerEdge, pane_header};
use crate::ui::slot_widgets::{
    CustomUiDispatcher, SlotDispatcher, clear_reviewer_filter_payload, lucide_15_icon,
    toggle_markup_category_payload, toggle_reviewer_filter_payload,
};
use crate::ui::theme::ChromeUiTokens;

const MAX_SNIPPET_CHARS: usize = 96;
const MAX_SCAN_DEPTH: usize = 256;

const REVIEW_PANE_I18N_KEYS: &[&str] = &[
    "common.apply",
    "common.cancel",
    "common.close",
    "common.comment",
    "comments.addComment",
    "comments.delete",
    "comments.edit",
    "comments.editComment",
    "comments.editEmpty",
    "comments.editText",
    "comments.newComment",
    "comments.next",
    "comments.previous",
    "comments.removeComment",
    "comments.reopen",
    "comments.replyPlaceholder",
    "comments.resolve",
    "comments.saveEdit",
    "comments.unknown",
    "disabledReason.noComments",
    "disabledReason.noReviewChanges",
    "disabledReason.reviewLockedChanges",
    "disabledReason.trackedOnly",
    "disabledReason.viewing",
    "navigation.goTo.countFiltered",
    "navigation.goTo.groups.body",
    "navigation.goTo.places.endnote",
    "navigation.goTo.places.footer",
    "navigation.goTo.places.footnote",
    "navigation.goTo.places.header",
    "review.accept",
    "review.acceptAllChanges",
    "review.deleted",
    "review.inserted",
    "review.movedFrom",
    "review.movedTo",
    "review.nextChange",
    "review.previousChange",
    "review.refusedIncompleteGroup",
    "review.reject",
    "review.rejectAllChanges",
    "review.reply",
    "review.replyCount",
    "review.resolved",
    "review.reviewingPane",
    "review.showComments",
    "review.showFormatting",
    "review.showInsertionsDeletions",
    "reviewers.all",
    "reviewers.label",
    "revisions.paragraphMarkDeleted",
    "revisions.paragraphMarkInserted",
    "revisions.runPropertiesChanged",
    "revisions.structuralDetails.cellDelete",
    "revisions.structuralDetails.cellInsert",
    "revisions.structuralDetails.cellMerge",
    "revisions.structuralDetails.numberingInsert",
    "revisions.structuralDetails.rowDelete",
    "revisions.structuralDetails.rowInsert",
];

/// Action buttons rendered in the Comments side pane with consistent Lucide icons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommentPaneAction {
    Create,
    Reply,
    Edit,
    Resolve,
    Reopen,
    Delete,
    SaveEdit,
    Cancel,
}

impl CommentPaneAction {
    /// All Comments side pane button actions.
    #[cfg(test)]
    pub(crate) const ALL: [Self; 8] = [
        Self::Create,
        Self::Reply,
        Self::Edit,
        Self::Resolve,
        Self::Reopen,
        Self::Delete,
        Self::SaveEdit,
        Self::Cancel,
    ];

    /// Returns the resolve/reopen action matching `done`.
    #[must_use]
    pub(crate) const fn resolve_toggle(done: bool) -> Self {
        if done { Self::Reopen } else { Self::Resolve }
    }

    /// Returns the Lucide icon for this Comments side pane button.
    #[must_use]
    pub(crate) const fn icon(self) -> IconName {
        match self {
            Self::Create => IconName::MessageSquarePlus,
            Self::Reply => IconName::Reply,
            Self::Edit => IconName::Pencil,
            Self::Resolve => IconName::CircleCheck,
            Self::Reopen => IconName::RotateCcw,
            Self::Delete => IconName::Trash,
            Self::SaveEdit => IconName::Check,
            Self::Cancel => IconName::X,
        }
    }
}

mod comment;
pub use self::comment::{
    all_review_pane_i18n_keys, create_comment_command, delete_comment_command,
    edit_comment_command, jump_to_change_group, jump_to_comment, render_comments_pane,
    render_reviewing_pane, reply_comment_command, resolve_comment_command,
};

pub(crate) use self::comment::{render_comments_pane_body, render_reviewing_pane_body};

mod reviewing_change_card;
use self::reviewing_change_card::{
    can_execute_cmd, disabled_reason_from, display_author, find_comment_anchor_in_layout,
    find_comment_anchor_paragraph, find_group_paragraph, format_group_snippet,
    make_command_request, move_selection_to_part_paragraph, parse_numeric_id,
    project_comment_thread, render_pane_notice_banner, render_reviewing_change_list,
    render_reviewing_filters, render_reviewing_header_bar, render_slot_icon_button,
    render_text_action_btn, revision_kind_label_key, rgba_to_hex, story_badge_key,
};

/// Callback submitting comment composer, reply, or edit text.
pub type CommentSubmitDispatcher = Rc<dyn Fn(Option<String>, String, &mut Window, &mut App)>;
/// Callback triggering an action on a specific comment identifier (`comment_id`).
pub type CommentIdDispatcher = Rc<dyn Fn(String, &mut Window, &mut App)>;
/// Callback cancelling active inline reply or edit mode.
pub type CommentCancelDispatcher = CustomUiDispatcher;
/// Callback jumping the caret and viewport to a revision [`RevisionChangeId`].
pub type ChangeGroupJumpDispatcher = Rc<dyn Fn(RevisionChangeId, &mut Window, &mut App)>;

/// Single reply entry projected inside a [`CommentsPaneThreadItem`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentsPaneReplyItem {
    /// OOXML comment `w:id`.
    pub comment_id: String,
    /// Reply author display name (`w:author`).
    pub author: String,
    /// Optional author initials (`w:initials`).
    pub initials: Option<String>,
    /// Optional ISO-8601 UTC timestamp (`w:date`).
    pub date: Option<String>,
    /// Plain-text reply body.
    pub text: String,
    /// Deterministic reviewer palette index (`0..8`).
    pub color_index: AuthorColorIndex,
}

/// Single comment thread item projected for the Comments side pane.
#[derive(Debug, Clone, PartialEq)]
pub struct CommentsPaneThreadItem {
    /// Root comment `w:id`.
    pub comment_id: String,
    /// Root comment author display name (`w:author`).
    pub author: String,
    /// Optional root author initials (`w:initials`).
    pub initials: Option<String>,
    /// Optional ISO-8601 UTC timestamp (`w:date`).
    pub date: Option<String>,
    /// Plain-text root comment body.
    pub text: String,
    /// Whether the thread is marked resolved (`w15:done="1"`).
    pub done: bool,
    /// Deterministic reviewer palette index (`0..8`).
    pub color_index: AuthorColorIndex,
    /// Zero-based anchored page index when layout metadata is available.
    pub anchor_page: Option<usize>,
    /// Vertical anchor coordinate in page points when layout metadata is available.
    pub anchor_y_pt: Option<f64>,
    /// Ordered replies belonging to this thread.
    pub replies: Vec<CommentsPaneReplyItem>,
    /// Whether this thread or one of its replies matches `session.active_comment_id()`.
    pub active: bool,
}

/// Snapshot model powering the collapsible Comments side pane.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CommentsPaneModel {
    /// Chronologically sorted comment threads.
    pub threads: Vec<CommentsPaneThreadItem>,
    /// Active selected comment identifier (`session.active_comment_id()`).
    pub active_comment_id: Option<String>,
    /// Whether creating a new comment is currently allowed.
    pub can_create: bool,
    /// Whether mutating existing comments (reply/edit/resolve/reopen/delete) is currently allowed.
    pub can_mutate_comments: bool,
    /// Whether stepping between comments (`comment.prev`/`comment.next`) is currently allowed.
    pub can_navigate: bool,
    /// Localized disabled reason explaining why comment creation/mutation is unavailable, if any.
    pub disabled_reason: Option<String>,
}

impl CommentsPaneModel {
    /// Projects threaded comments and capability flags directly from `session` and optional `layout`.
    #[must_use]
    pub fn from_session(session: &EditorSession, layout: Option<&DocumentLayout>) -> Self {
        let threads = CommentService::list_threads(session.package(), layout).unwrap_or_default();
        let author_colors = RevisionInventory::scan(session.package())
            .map(|inv| inv.author_colors)
            .unwrap_or_default();
        Self::from_threads(session, &threads, &author_colors)
    }

    /// Projects [`CommentsPaneModel`] from pre-scanned `threads` and `author_colors` without re-scanning XML.
    #[must_use]
    pub fn from_threads(
        session: &EditorSession,
        threads: &[CommentThread],
        author_colors: &BTreeMap<String, AuthorColorIndex>,
    ) -> Self {
        let active_comment_id = session.active_comment_id().map(str::to_owned);
        let mut sorted: Vec<(usize, &CommentThread)> = threads.iter().enumerate().collect();
        sorted.sort_by(|(idx_a, a), (idx_b, b)| {
            let key_a = (
                a.root.date.is_none(),
                a.root.date.as_deref(),
                parse_numeric_id(&a.root.id),
                a.root.id.as_str(),
                *idx_a,
            );
            let key_b = (
                b.root.date.is_none(),
                b.root.date.as_deref(),
                parse_numeric_id(&b.root.id),
                b.root.id.as_str(),
                *idx_b,
            );
            key_a.cmp(&key_b)
        });

        let projected_threads = sorted
            .into_iter()
            .map(|(_, thread)| {
                project_comment_thread(thread, active_comment_id.as_deref(), author_colors)
            })
            .collect();

        let create_state = can_execute_cmd(session, "comment.create");
        let mutate_state = can_execute_cmd(session, "comment.delete");
        let nav_state = can_execute_cmd(session, "comment.next");
        let can_create = create_state.enabled;
        let can_mutate_comments = mutate_state.enabled;
        let can_navigate = nav_state.enabled;
        let disabled_reason = if !can_create {
            disabled_reason_from(create_state).or_else(|| disabled_reason_from(mutate_state))
        } else if !can_mutate_comments {
            disabled_reason_from(mutate_state)
        } else {
            None
        };

        Self {
            threads: projected_threads,
            active_comment_id,
            can_create,
            can_mutate_comments,
            can_navigate,
            disabled_reason,
        }
    }
}

/// Single visible tracked-change group projected for the Reviewing side pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewingPaneChangeItem {
    /// Atomic revision group identifier.
    pub group_id: RevisionChangeId,
    /// Primary revision author display name (`w:author`).
    pub author: String,
    /// Optional ISO-8601 UTC timestamp (`w:date`).
    pub date: Option<String>,
    /// Translation key in `rocx-i18n` describing `primary_kind`.
    pub kind_label_key: &'static str,
    /// Compact plain-text summary snippet extracted from member atoms.
    pub snippet: String,
    /// Localized story label badge (Main text, Header, Footer, Footnote, Endnote).
    pub story_badge: String,
    /// Deterministic reviewer palette index (`0..8`).
    pub color_index: AuthorColorIndex,
    /// Whether `group_id` matches `session.active_change_id()`.
    pub active: bool,
    /// Whether any member atom is locked by a content control.
    pub locked: bool,
    /// Primary OPC part containing this change group.
    pub primary_part_id: PartId,
}

/// Snapshot model powering the collapsible Reviewing side pane.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReviewingPaneModel {
    /// Visible tracked change groups matching the active `MarkupFilter`.
    pub items: Vec<ReviewingPaneChangeItem>,
    /// Total number of tracked change groups in the document (including hidden ones).
    pub total_count: usize,
    /// Number of visible change groups (`items.len()`).
    pub visible_count: usize,
    /// Sorted unique reviewer display names across document revisions.
    pub reviewers: Vec<String>,
    /// Deterministic reviewer palette assignments (`author -> 0..8`).
    pub author_colors: BTreeMap<String, AuthorColorIndex>,
    /// Active selected change group identifier (`session.active_change_id()`).
    pub active_change_id: Option<RevisionChangeId>,
    /// Active markup visibility filter snapshot.
    pub filter: MarkupFilter,
    /// Whether `review.acceptAll` is currently allowed.
    pub can_accept_all: bool,
    /// Whether `review.rejectAll` is currently allowed.
    pub can_reject_all: bool,
    /// Whether stepping between visible changes (`review.prevChange`/`review.nextChange`) is allowed.
    pub can_navigate: bool,
    /// Localized disabled reason explaining why Accept/Reject actions are gated, if any.
    pub disabled_reason: Option<String>,
}

impl ReviewingPaneModel {
    /// Scans `session`'s package and projects [`ReviewingPaneModel`] under the active filter and protection.
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let inventory = RevisionInventory::scan(session.package()).unwrap_or_default();
        Self::from_inventory(session, &inventory)
    }

    /// Projects [`ReviewingPaneModel`] from a pre-scanned `RevisionInventory` without re-scanning XML.
    #[must_use]
    pub fn from_inventory(session: &EditorSession, inventory: &RevisionInventory) -> Self {
        let cat = catalog(session.locale());
        let filter = session.markup_filter().clone();
        let active_change_id = session.active_change_id();
        let total_count = inventory.groups.len();
        let pkg = session.package();

        let items: Vec<ReviewingPaneChangeItem> = inventory
            .groups
            .iter()
            .filter(|group| group.is_visible(&filter))
            .map(|group| {
                let color_index = inventory
                    .author_colors
                    .get(&group.author)
                    .copied()
                    .unwrap_or_default();
                ReviewingPaneChangeItem {
                    group_id: group.group_id,
                    author: group.author.clone(),
                    date: group.date.clone(),
                    kind_label_key: revision_kind_label_key(group.primary_kind),
                    snippet: format_group_snippet(group),
                    story_badge: cat.translate(story_badge_key(pkg, &group.primary_part_id)),
                    color_index,
                    active: active_change_id == Some(group.group_id),
                    locked: group.locked,
                    primary_part_id: group.primary_part_id.clone(),
                }
            })
            .collect();
        let visible_count = items.len();

        let accept_state = can_execute_cmd(session, "review.acceptAll");
        let reject_state = can_execute_cmd(session, "review.rejectAll");
        let nav_state = can_execute_cmd(session, "review.nextChange");
        let can_accept_all = accept_state.enabled;
        let can_reject_all = reject_state.enabled;
        let can_navigate = nav_state.enabled;
        let disabled_reason =
            disabled_reason_from(accept_state).or_else(|| disabled_reason_from(reject_state));

        Self {
            items,
            total_count,
            visible_count,
            reviewers: inventory.reviewers.clone(),
            author_colors: inventory.author_colors.clone(),
            active_change_id,
            filter,
            can_accept_all,
            can_reject_all,
            can_navigate,
            disabled_reason,
        }
    }
}

/// Props required to render the collapsible Comments side pane.
pub struct CommentsPaneProps<'a> {
    /// Current desktop window state.
    pub state: &'a DocumentWindowState,
    /// Memoized Comments pane snapshot model.
    pub model: &'a CommentsPaneModel,
    /// Persistent text input entity for creating root comments.
    pub composer_input: &'a Entity<InputState>,
    /// Persistent text input entity for inline thread replies.
    pub reply_input: &'a Entity<InputState>,
    /// Persistent text input entity for inline comment edits.
    pub edit_input: &'a Entity<InputState>,
    /// Root comment `w:id` currently showing its inline reply input, if any.
    pub active_reply_comment_id: Option<&'a str>,
    /// Comment or reply `w:id` currently open for inline editing, if any.
    pub editing_comment_id: Option<&'a str>,
    /// Active UI palette tokens.
    pub tokens: ChromeUiTokens,
    /// Slot dispatcher for `comment.prev`, `comment.next`, etc.
    pub on_slot: SlotDispatcher,
    /// Pane close button callback.
    pub on_close: CustomUiDispatcher,
    /// Submits root comment composer text.
    pub on_create_comment: CommentSubmitDispatcher,
    /// Opens inline reply mode for `comment_id`.
    pub on_start_reply: CommentIdDispatcher,
    /// Submits inline reply text (`parent_comment_id`, `text`).
    pub on_submit_reply: CommentSubmitDispatcher,
    /// Opens inline edit mode for `comment_id`.
    pub on_start_edit: CommentIdDispatcher,
    /// Submits inline edit text (`comment_id`, `text`).
    pub on_submit_edit: CommentSubmitDispatcher,
    /// Cancels active inline reply or edit mode.
    pub on_cancel_inline: CommentCancelDispatcher,
    /// Resolves or reopens `comment_id`.
    pub on_toggle_resolve: CommentIdDispatcher,
    /// Deletes `comment_id` (and descendants if root).
    pub on_delete_comment: CommentIdDispatcher,
    /// Selects `comment_id` and scrolls the viewport to its anchor.
    pub on_jump_comment: CommentIdDispatcher,
}

/// Props required to render the collapsible Reviewing side pane.
pub struct ReviewingPaneProps<'a> {
    /// Current desktop window state.
    pub state: &'a DocumentWindowState,
    /// Memoized Reviewing pane snapshot model.
    pub model: &'a ReviewingPaneModel,
    /// Active UI palette tokens.
    pub tokens: ChromeUiTokens,
    /// Slot dispatcher for `review.accept`, `review.reject`, `review.accept_all`, `review.reject_all`,
    /// `review.prev_change`, `review.next_change`, and `review.show_markup`.
    pub on_slot: SlotDispatcher,
    /// Pane close button callback.
    pub on_close: CustomUiDispatcher,
    /// Selects `group_id` and scrolls the viewport to its anchor paragraph.
    pub on_jump_change: ChangeGroupJumpDispatcher,
}

#[cfg(test)]
mod tests;
