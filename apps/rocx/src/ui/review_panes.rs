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
        if done {
            Self::Reopen
        } else {
            Self::Resolve
        }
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

/// Returns all `rocx-i18n` translation keys rendered by the Comments and Reviewing side panes.
#[must_use]
pub const fn all_review_pane_i18n_keys() -> &'static [&'static str] {
    REVIEW_PANE_I18N_KEYS
}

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

/// Builds a `comment.create` command request for `text`.
pub fn create_comment_command(text: &str) -> Result<CommandRequest, EngineError> {
    make_command_request("comment.create", json!({ "text": text }))
}

/// Builds a `comment.reply` command request targeting `parent_comment_id`.
pub fn reply_comment_command(
    parent_comment_id: &str,
    text: &str,
) -> Result<CommandRequest, EngineError> {
    make_command_request(
        "comment.reply",
        json!({ "parentCommentId": parent_comment_id, "text": text }),
    )
}

/// Builds a `comment.edit` command request updating `comment_id` text.
pub fn edit_comment_command(comment_id: &str, text: &str) -> Result<CommandRequest, EngineError> {
    make_command_request(
        "comment.edit",
        json!({ "commentId": comment_id, "text": text }),
    )
}

/// Builds a `comment.resolve` (`done == true`) or `comment.reopen` (`done == false`) command request.
pub fn resolve_comment_command(
    comment_id: &str,
    done: bool,
) -> Result<CommandRequest, EngineError> {
    let name = if done {
        "comment.resolve"
    } else {
        "comment.reopen"
    };
    make_command_request(name, json!({ "commentId": comment_id }))
}

/// Builds a `comment.delete` command request for `comment_id`.
pub fn delete_comment_command(comment_id: &str) -> Result<CommandRequest, EngineError> {
    make_command_request("comment.delete", json!({ "commentId": comment_id }))
}

/// Selects `comment_id`, moves `session`'s selection to its anchor paragraph when found,
/// and returns `(page_index, y_pt)` for viewport scrolling when layout geometry exists.
pub fn jump_to_comment(session: &mut EditorSession, comment_id: &str) -> Option<(usize, f64)> {
    session.set_active_comment_id(Some(comment_id.to_owned()));
    let threads = CommentService::list_threads(session.package(), None).unwrap_or_default();
    let matched = threads
        .iter()
        .find(|t| t.root.id == comment_id || t.replies.iter().any(|reply| reply.id == comment_id));
    let anchor_id = matched.map_or(comment_id, |t| t.root.id.as_str());
    let preferred_part = matched.and_then(|t| t.anchored_part.as_ref());

    if let Some((part_id, para_id)) =
        find_comment_anchor_paragraph(session.package(), anchor_id, preferred_part)
    {
        move_selection_to_part_paragraph(session, &part_id, para_id);
    }

    if let Some(layout) = session.cached_layout()
        && let Some((page_index, y_pt)) = find_comment_anchor_in_layout(layout, anchor_id)
    {
        return Some((page_index, y_pt));
    }

    session
        .caret_rect()
        .ok()
        .flatten()
        .map(|rect| (rect.page_index, rect.top_pt))
}

/// Selects `group_id`, moves `session`'s selection to the change paragraph when found,
/// and returns `(page_index, y_pt)` for viewport scrolling when layout geometry exists.
pub fn jump_to_change_group(
    session: &mut EditorSession,
    group_id: RevisionChangeId,
) -> Option<(usize, f64)> {
    let inv = RevisionInventory::scan(session.package()).ok()?;
    let group = inv.group(group_id)?.clone();
    session.set_active_change_id(Some(group_id));
    if let Some((part_id, para_id)) = find_group_paragraph(session.package(), &group) {
        move_selection_to_part_paragraph(session, &part_id, para_id);
    }
    session
        .caret_rect()
        .ok()
        .flatten()
        .map(|rect| (rect.page_index, rect.top_pt))
}

/// Renders the body contents of the Comments side pane (`ActivePanel::Comments`) without outer dock chrome.
#[must_use]
pub(crate) fn render_comments_pane_body(props: &CommentsPaneProps<'_>, cx: &App) -> AnyElement {
    let cat = catalog(props.state.session.locale());
    let mut body = v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .child(render_comments_toolbar(props, cat, cx))
        .child(render_comments_composer(props, cat, cx));

    if !props.model.can_create
        && let Some(reason) = props.model.disabled_reason.as_ref()
    {
        body = body.child(render_pane_notice_banner(reason.clone(), props.tokens, cx));
    }

    body.child(render_comments_thread_list(props, cat, cx))
        .into_any_element()
}

/// Renders the collapsible Comments side pane (`ActivePanel::Comments`) with composer, thread cards, and RTL divider.
#[must_use]
pub fn render_comments_pane(props: &CommentsPaneProps<'_>, cx: &App) -> AnyElement {
    let cat = catalog(props.state.session.locale());
    let pane = v_flex()
        .id("rocx-comments-pane")
        .flex_none()
        .w(px(280.0))
        .h_full();
    let header_title = cat.translate("review.showComments");
    let close_tip = cat.translate("common.close");
    let body = render_comments_pane_body(props, cx);

    let border_edge = SidePaneLogicalDividerEdge::for_panel(ActivePanel::Comments)
        .unwrap_or(SidePaneLogicalDividerEdge::Start);
    border_edge
        .apply_border(pane, cx)
        .border_color(props.tokens.ribbon_border)
        .bg(props.tokens.pane_bg)
        .child(pane_header(
            header_title,
            close_tip,
            props.tokens,
            Rc::clone(&props.on_close),
            cx,
        ))
        .child(body)
        .into_any_element()
}

/// Renders the body contents of the Reviewing side pane (`ActivePanel::Reviewing`) without outer dock chrome.
#[must_use]
pub(crate) fn render_reviewing_pane_body(props: &ReviewingPaneProps<'_>, cx: &App) -> AnyElement {
    let cat = catalog(props.state.session.locale());
    let mut body = v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .child(render_reviewing_header_bar(props, cat, cx))
        .child(render_reviewing_filters(props, cat, cx));

    if let Some(reason) = props.model.disabled_reason.as_ref()
        && props.model.visible_count > 0
    {
        body = body.child(render_pane_notice_banner(reason.clone(), props.tokens, cx));
    }

    body.child(render_reviewing_change_list(props, cat, cx))
        .into_any_element()
}

/// Renders the collapsible Reviewing side pane (`ActivePanel::Reviewing`) with filters, summary, cards, and RTL divider.
#[must_use]
pub fn render_reviewing_pane(props: &ReviewingPaneProps<'_>, cx: &App) -> AnyElement {
    let cat = catalog(props.state.session.locale());
    let pane = v_flex()
        .id("rocx-reviewing-pane")
        .flex_none()
        .w(px(280.0))
        .h_full();
    let body = render_reviewing_pane_body(props, cx);

    let border_edge = SidePaneLogicalDividerEdge::for_panel(ActivePanel::Reviewing)
        .unwrap_or(SidePaneLogicalDividerEdge::Start);
    border_edge
        .apply_border(pane, cx)
        .border_color(props.tokens.ribbon_border)
        .bg(props.tokens.pane_bg)
        .child(pane_header(
            cat.translate("review.reviewingPane"),
            cat.translate("common.close"),
            props.tokens,
            Rc::clone(&props.on_close),
            cx,
        ))
        .child(body)
        .into_any_element()
}

fn render_comments_toolbar(props: &CommentsPaneProps<'_>, cat: &Catalog, cx: &App) -> AnyElement {
    let prev_slot = slot_state(&props.state.session, "comment.prev");
    let next_slot = slot_state(&props.state.session, "comment.next");
    let on_prev = Rc::clone(&props.on_slot);
    let on_next = Rc::clone(&props.on_slot);

    h_flex()
        .flex_none()
        .w_full()
        .flex_row_dir(cx)
        .justify_between()
        .items_center()
        .px_2()
        .py_1p5()
        .border_b_1()
        .border_color(props.tokens.ribbon_border)
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(cx.theme().muted_foreground)
                .child(props.model.threads.len().to_string()),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .gap_1()
                .child(render_slot_icon_button(
                    "comments-pane-prev-btn",
                    IconName::ChevronUp,
                    cat.translate("comments.previous"),
                    &prev_slot,
                    move |w, cx| on_prev("comment.prev", None, w, cx),
                ))
                .child(render_slot_icon_button(
                    "comments-pane-next-btn",
                    IconName::ChevronDown,
                    cat.translate("comments.next"),
                    &next_slot,
                    move |w, cx| on_next("comment.next", None, w, cx),
                )),
        )
        .into_any_element()
}

fn render_comments_composer(props: &CommentsPaneProps<'_>, cat: &Catalog, cx: &App) -> AnyElement {
    let input = props.composer_input.clone();
    let on_create = Rc::clone(&props.on_create_comment);
    let enabled = props.model.can_create;
    let tip = if enabled {
        cat.translate("comments.newComment")
    } else {
        props
            .model
            .disabled_reason
            .clone()
            .unwrap_or_else(|| cat.translate("disabledReason.viewing"))
    };

    v_flex()
        .flex_none()
        .w_full()
        .p_2()
        .gap_1p5()
        .border_b_1()
        .border_color(props.tokens.ribbon_border)
        .child(Input::new(props.composer_input).small())
        .child(
            h_flex().flex_row_dir(cx).justify_end().child(
                Button::new("comments-pane-create-btn")
                    .icon(lucide_15_icon(CommentPaneAction::Create.icon()))
                    .label(cat.translate("common.comment"))
                    .xsmall()
                    .primary()
                    .disabled(!enabled)
                    .tooltip(tip)
                    .when(!enabled, |b| b.opacity(0.5).cursor_not_allowed())
                    .when(enabled, |b| {
                        b.on_click(move |_, window, cx| {
                            let text = input.read(cx).value().to_string();
                            on_create(None, text, window, cx);
                        })
                    }),
            ),
        )
        .into_any_element()
}

fn render_comments_thread_list(
    props: &CommentsPaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let mut list = v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_y_scrollbar()
        .p_2()
        .gap_2();

    if props.model.threads.is_empty() {
        return list
            .child(
                div()
                    .p_2()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate("disabledReason.noComments")),
            )
            .into_any_element();
    }

    for (idx, thread) in props.model.threads.iter().enumerate() {
        list = list.child(render_comment_thread_card(props, thread, idx, cat, cx));
    }

    list.into_any_element()
}

fn render_comment_thread_card(
    props: &CommentsPaneProps<'_>,
    thread: &CommentsPaneThreadItem,
    idx: usize,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let card_border = if thread.active {
        props.tokens.active_chip_border
    } else {
        props.tokens.ribbon_border
    };
    let card_bg = if thread.active {
        props.tokens.active_chip_bg
    } else {
        props.tokens.ribbon_group_bg
    };

    let mut card = v_flex()
        .id(SharedString::from(format!("comments-thread-card-{idx}")))
        .w_full()
        .p_2()
        .gap_1p5()
        .rounded_sm()
        .border_1()
        .border_color(card_border)
        .bg(card_bg)
        .child(render_comment_card_header(props, thread, idx, cat, cx));

    if props.editing_comment_id == Some(thread.comment_id.as_str()) {
        card = card.child(render_comment_inline_edit(
            props,
            &thread.comment_id,
            &format!("root-{idx}"),
            cat,
            cx,
        ));
    } else {
        card = card.child(render_comment_jump_body(
            &format!("comments-thread-jump-{idx}"),
            &thread.comment_id,
            &thread.text,
            thread.done,
            Rc::clone(&props.on_jump_comment),
            cx,
        ));
    }

    card = card.child(render_comment_root_actions(props, thread, idx, cat, cx));

    if !thread.replies.is_empty() {
        card = card.child(render_comment_replies(props, thread, idx, cat, cx));
    }

    if props.active_reply_comment_id == Some(thread.comment_id.as_str()) {
        card = card.child(render_comment_inline_reply(
            props,
            &thread.comment_id,
            idx,
            cat,
            cx,
        ));
    }

    card.into_any_element()
}

fn render_comment_card_header(
    props: &CommentsPaneProps<'_>,
    thread: &CommentsPaneThreadItem,
    idx: usize,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let on_jump = Rc::clone(&props.on_jump_comment);
    let cid = thread.comment_id.clone();
    let author = display_author(&thread.author, cat);
    let color_hex = rgba_to_hex(author_markup_color(thread.color_index));
    let page_badge = thread.anchor_page.map(|p| (p + 1).to_string());

    h_flex()
        .id(SharedString::from(format!("comments-thread-head-{idx}")))
        .flex_row_dir(cx)
        .justify_between()
        .items_center()
        .gap_1()
        .cursor_pointer()
        .on_click(move |_, window, cx| on_jump(cid.clone(), window, cx))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1p5()
                .min_w_0()
                .child(
                    div()
                        .size(px(8.0))
                        .rounded_full()
                        .bg(gpui_kit::rgb(color_hex)),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .child(author),
                ),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1()
                .when(thread.done, |row| {
                    row.child(
                        div()
                            .px_1()
                            .rounded_xs()
                            .bg(props.tokens.active_chip_bg)
                            .text_xs()
                            .child(cat.translate("review.resolved")),
                    )
                })
                .when_some(page_badge, |row, p| {
                    row.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(p),
                    )
                }),
        )
        .into_any_element()
}

fn render_comment_jump_body(
    id: &str,
    comment_id: &str,
    text: &str,
    muted: bool,
    on_jump: CommentIdDispatcher,
    cx: &App,
) -> AnyElement {
    let cid = comment_id.to_owned();
    let body = text.to_owned();
    div()
        .id(SharedString::from(id.to_owned()))
        .text_xs()
        .when(muted, |d| d.text_color(cx.theme().muted_foreground))
        .cursor_pointer()
        .on_click(move |_, window, cx| on_jump(cid.clone(), window, cx))
        .child(body)
        .into_any_element()
}

fn render_comment_root_actions(
    props: &CommentsPaneProps<'_>,
    thread: &CommentsPaneThreadItem,
    idx: usize,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let enabled = props.model.can_mutate_comments;
    let tip_override = if enabled {
        None
    } else {
        props.model.disabled_reason.as_deref()
    };
    let on_reply = Rc::clone(&props.on_start_reply);
    let on_edit = Rc::clone(&props.on_start_edit);
    let on_resolve = Rc::clone(&props.on_toggle_resolve);
    let on_delete = Rc::clone(&props.on_delete_comment);
    let id_reply = thread.comment_id.clone();
    let id_edit = thread.comment_id.clone();
    let id_resolve = thread.comment_id.clone();
    let id_delete = thread.comment_id.clone();
    let resolve_label = if thread.done {
        cat.translate("comments.reopen")
    } else {
        cat.translate("comments.resolve")
    };

    h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .gap_1()
        .child(render_text_action_btn(
            &format!("comment-reply-btn-{idx}"),
            Some(CommentPaneAction::Reply.icon()),
            cat.translate("review.reply"),
            enabled,
            tip_override,
            move |w, cx| on_reply(id_reply.clone(), w, cx),
        ))
        .child(render_text_action_btn(
            &format!("comment-edit-btn-{idx}"),
            Some(CommentPaneAction::Edit.icon()),
            cat.translate("comments.edit"),
            enabled,
            tip_override,
            move |w, cx| on_edit(id_edit.clone(), w, cx),
        ))
        .child(render_text_action_btn(
            &format!("comment-resolve-btn-{idx}"),
            Some(CommentPaneAction::resolve_toggle(thread.done).icon()),
            resolve_label,
            enabled,
            tip_override,
            move |w, cx| on_resolve(id_resolve.clone(), w, cx),
        ))
        .child(render_text_action_btn(
            &format!("comment-delete-btn-{idx}"),
            Some(CommentPaneAction::Delete.icon()),
            cat.translate("comments.delete"),
            enabled,
            tip_override,
            move |w, cx| on_delete(id_delete.clone(), w, cx),
        ))
        .into_any_element()
}

fn render_comment_replies(
    props: &CommentsPaneProps<'_>,
    thread: &CommentsPaneThreadItem,
    thread_idx: usize,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let count_text = cat
        .format(
            "review.replyCount",
            &[("count", &thread.replies.len().to_string())],
        )
        .unwrap_or_else(|_| thread.replies.len().to_string());
    let mut box_col = v_flex().w_full().gap_1().ps(px(10.0), cx).child(
        div()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(count_text),
    );

    for (reply_idx, reply) in thread.replies.iter().enumerate() {
        box_col = box_col.child(render_single_reply_card(
            props, reply, thread_idx, reply_idx, cat, cx,
        ));
    }
    box_col.into_any_element()
}

fn render_single_reply_card(
    props: &CommentsPaneProps<'_>,
    reply: &CommentsPaneReplyItem,
    thread_idx: usize,
    reply_idx: usize,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let color_hex = rgba_to_hex(author_markup_color(reply.color_index));
    let author = display_author(&reply.author, cat);
    let enabled = props.model.can_mutate_comments;
    let tip_override = if enabled {
        None
    } else {
        props.model.disabled_reason.as_deref()
    };
    let on_edit = Rc::clone(&props.on_start_edit);
    let on_delete = Rc::clone(&props.on_delete_comment);
    let id_edit = reply.comment_id.clone();
    let id_delete = reply.comment_id.clone();

    let mut reply_card = v_flex()
        .w_full()
        .gap_1()
        .ps(px(8.0), cx)
        .border_s(px(2.0), cx)
        .border_color(gpui_kit::rgb(color_hex))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .child(author),
        );

    if props.editing_comment_id == Some(reply.comment_id.as_str()) {
        reply_card = reply_card.child(render_comment_inline_edit(
            props,
            &reply.comment_id,
            &format!("reply-{thread_idx}-{reply_idx}"),
            cat,
            cx,
        ));
    } else {
        reply_card = reply_card
            .child(div().text_xs().child(reply.text.clone()))
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .flex_wrap()
                    .gap_1()
                    .child(render_text_action_btn(
                        &format!("reply-edit-btn-{thread_idx}-{reply_idx}"),
                        Some(CommentPaneAction::Edit.icon()),
                        cat.translate("comments.edit"),
                        enabled,
                        tip_override,
                        move |w, cx| on_edit(id_edit.clone(), w, cx),
                    ))
                    .child(render_text_action_btn(
                        &format!("reply-delete-btn-{thread_idx}-{reply_idx}"),
                        Some(CommentPaneAction::Delete.icon()),
                        cat.translate("comments.delete"),
                        enabled,
                        tip_override,
                        move |w, cx| on_delete(id_delete.clone(), w, cx),
                    )),
            );
    }

    reply_card.into_any_element()
}

fn render_comment_inline_reply(
    props: &CommentsPaneProps<'_>,
    parent_id: &str,
    idx: usize,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let input = props.reply_input.clone();
    let on_submit = Rc::clone(&props.on_submit_reply);
    let on_cancel = Rc::clone(&props.on_cancel_inline);
    let pid = parent_id.to_owned();
    let enabled = props.model.can_mutate_comments;

    v_flex()
        .w_full()
        .pt_1()
        .gap_1()
        .child(Input::new(props.reply_input).small())
        .child(
            h_flex()
                .flex_row_dir(cx)
                .justify_end()
                .gap_1()
                .child(
                    Button::new(SharedString::from(format!("reply-cancel-btn-{idx}")))
                        .icon(lucide_15_icon(CommentPaneAction::Cancel.icon()))
                        .label(cat.translate("common.cancel"))
                        .xsmall()
                        .ghost()
                        .on_click(move |_, window, cx| on_cancel(window, cx)),
                )
                .child(
                    Button::new(SharedString::from(format!("reply-submit-btn-{idx}")))
                        .icon(lucide_15_icon(CommentPaneAction::Reply.icon()))
                        .label(cat.translate("review.reply"))
                        .xsmall()
                        .primary()
                        .disabled(!enabled)
                        .when(enabled, |b| {
                            b.on_click(move |_, window, cx| {
                                let text = input.read(cx).value().to_string();
                                on_submit(Some(pid.clone()), text, window, cx);
                            })
                        }),
                ),
        )
        .into_any_element()
}

fn render_comment_inline_edit(
    props: &CommentsPaneProps<'_>,
    comment_id: &str,
    key_suffix: &str,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let input = props.edit_input.clone();
    let on_submit = Rc::clone(&props.on_submit_edit);
    let on_cancel = Rc::clone(&props.on_cancel_inline);
    let cid = comment_id.to_owned();
    let enabled = props.model.can_mutate_comments;

    v_flex()
        .w_full()
        .pt_1()
        .gap_1()
        .child(Input::new(props.edit_input).small())
        .child(
            h_flex()
                .flex_row_dir(cx)
                .justify_end()
                .gap_1()
                .child(
                    Button::new(SharedString::from(format!("edit-cancel-{key_suffix}")))
                        .icon(lucide_15_icon(CommentPaneAction::Cancel.icon()))
                        .label(cat.translate("common.cancel"))
                        .xsmall()
                        .ghost()
                        .on_click(move |_, window, cx| on_cancel(window, cx)),
                )
                .child(
                    Button::new(SharedString::from(format!("edit-save-{key_suffix}")))
                        .icon(lucide_15_icon(CommentPaneAction::SaveEdit.icon()))
                        .label(cat.translate("comments.saveEdit"))
                        .xsmall()
                        .primary()
                        .disabled(!enabled)
                        .when(enabled, |b| {
                            b.on_click(move |_, window, cx| {
                                let text = input.read(cx).value().to_string();
                                on_submit(Some(cid.clone()), text, window, cx);
                            })
                        }),
                ),
        )
        .into_any_element()
}

fn render_reviewing_header_bar(
    props: &ReviewingPaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let count_text = cat
        .format(
            "navigation.goTo.countFiltered",
            &[
                ("shown", &props.model.visible_count.to_string()),
                ("total", &props.model.total_count.to_string()),
            ],
        )
        .unwrap_or_else(|_| format!("{}/{}", props.model.visible_count, props.model.total_count));

    let prev_slot = slot_state(&props.state.session, "review.prev_change");
    let next_slot = slot_state(&props.state.session, "review.next_change");
    let accept_all_slot = slot_state(&props.state.session, "review.accept_all");
    let reject_all_slot = slot_state(&props.state.session, "review.reject_all");

    let on_prev = Rc::clone(&props.on_slot);
    let on_next = Rc::clone(&props.on_slot);
    let on_accept_all = Rc::clone(&props.on_slot);
    let on_reject_all = Rc::clone(&props.on_slot);

    v_flex()
        .flex_none()
        .w_full()
        .p_2()
        .gap_1p5()
        .border_b_1()
        .border_color(props.tokens.ribbon_border)
        .child(
            h_flex()
                .flex_row_dir(cx)
                .justify_between()
                .items_center()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(cx.theme().muted_foreground)
                        .child(count_text),
                )
                .child(
                    h_flex()
                        .flex_row_dir(cx)
                        .gap_1()
                        .child(render_slot_icon_button(
                            "reviewing-pane-prev-btn",
                            IconName::ChevronUp,
                            cat.translate("review.previousChange"),
                            &prev_slot,
                            move |w, cx| on_prev("review.prev_change", None, w, cx),
                        ))
                        .child(render_slot_icon_button(
                            "reviewing-pane-next-btn",
                            IconName::ChevronDown,
                            cat.translate("review.nextChange"),
                            &next_slot,
                            move |w, cx| on_next("review.next_change", None, w, cx),
                        )),
                ),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .flex_wrap()
                .gap_1()
                .child(render_slot_label_button(
                    "reviewing-pane-accept-all-btn",
                    cat.translate("review.acceptAllChanges"),
                    &accept_all_slot,
                    props.model.disabled_reason.as_deref(),
                    move |w, cx| on_accept_all("review.accept_all", None, w, cx),
                ))
                .child(render_slot_label_button(
                    "reviewing-pane-reject-all-btn",
                    cat.translate("review.rejectAllChanges"),
                    &reject_all_slot,
                    props.model.disabled_reason.as_deref(),
                    move |w, cx| on_reject_all("review.reject_all", None, w, cx),
                )),
        )
        .into_any_element()
}

fn render_reviewing_filters(props: &ReviewingPaneProps<'_>, cat: &Catalog, cx: &App) -> AnyElement {
    let all_selected = props.model.filter.hidden_authors.is_empty();
    let on_all = Rc::clone(&props.on_slot);
    let mut reviewer_chips =
        h_flex()
            .flex_row_dir(cx)
            .flex_wrap()
            .gap_1()
            .child(render_filter_chip(
                "reviewing-filter-all",
                cat.translate("reviewers.all"),
                all_selected,
                None,
                props.tokens,
                move |w, cx| {
                    on_all(
                        "review.show_markup",
                        Some(clear_reviewer_filter_payload()),
                        w,
                        cx,
                    )
                },
                cx,
            ));

    for (idx, reviewer) in props.model.reviewers.iter().enumerate() {
        let on_rev = Rc::clone(&props.on_slot);
        let payload = toggle_reviewer_filter_payload(&props.model.filter, reviewer);
        let visible = props.model.filter.is_author_visible(reviewer);
        let color = props
            .model
            .author_colors
            .get(reviewer)
            .copied()
            .unwrap_or_default();
        reviewer_chips = reviewer_chips.child(render_filter_chip(
            &format!("reviewing-filter-author-{idx}"),
            reviewer.clone(),
            visible,
            Some(rgba_to_hex(author_markup_color(color))),
            props.tokens,
            move |w, cx| on_rev("review.show_markup", Some(payload.clone()), w, cx),
            cx,
        ));
    }

    let on_ins = Rc::clone(&props.on_slot);
    let ins_payload =
        toggle_markup_category_payload(&props.model.filter, "showInsertionsDeletions");
    let on_fmt = Rc::clone(&props.on_slot);
    let fmt_payload = toggle_markup_category_payload(&props.model.filter, "showFormatting");

    v_flex()
        .flex_none()
        .w_full()
        .p_2()
        .gap_1p5()
        .border_b_1()
        .border_color(props.tokens.ribbon_border)
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("reviewers.label")),
        )
        .child(reviewer_chips)
        .child(
            h_flex()
                .flex_row_dir(cx)
                .flex_wrap()
                .gap_1()
                .child(render_filter_chip(
                    "reviewing-cat-insdel",
                    cat.translate("review.showInsertionsDeletions"),
                    props.model.filter.show_insertions_deletions,
                    None,
                    props.tokens,
                    move |w, cx| on_ins("review.show_markup", Some(ins_payload.clone()), w, cx),
                    cx,
                ))
                .child(render_filter_chip(
                    "reviewing-cat-fmt",
                    cat.translate("review.showFormatting"),
                    props.model.filter.show_formatting,
                    None,
                    props.tokens,
                    move |w, cx| on_fmt("review.show_markup", Some(fmt_payload.clone()), w, cx),
                    cx,
                )),
        )
        .into_any_element()
}

fn render_reviewing_change_list(
    props: &ReviewingPaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let mut list = v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_y_scrollbar()
        .p_2()
        .gap_2();

    if props.model.items.is_empty() {
        return list
            .child(
                div()
                    .p_2()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate("disabledReason.noReviewChanges")),
            )
            .into_any_element();
    }

    for (idx, item) in props.model.items.iter().enumerate() {
        list = list.child(render_reviewing_change_card(props, item, idx, cat, cx));
    }

    list.into_any_element()
}

fn render_reviewing_change_card(
    props: &ReviewingPaneProps<'_>,
    item: &ReviewingPaneChangeItem,
    idx: usize,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let border_color = if item.active {
        props.tokens.active_chip_border
    } else {
        props.tokens.ribbon_border
    };
    let bg_color = if item.active {
        props.tokens.active_chip_bg
    } else {
        props.tokens.ribbon_group_bg
    };
    let color_hex = rgba_to_hex(author_markup_color(item.color_index));
    let author = display_author(&item.author, cat);
    let kind_label = cat.translate(item.kind_label_key);
    let gid = item.group_id;
    let on_jump = Rc::clone(&props.on_jump_change);

    let clickable_body = v_flex()
        .id(SharedString::from(format!("reviewing-item-jump-{idx}")))
        .w_full()
        .gap_1()
        .cursor_pointer()
        .on_click(move |_, window, cx| on_jump(gid, window, cx))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .justify_between()
                .items_center()
                .gap_1()
                .child(
                    h_flex()
                        .flex_row_dir(cx)
                        .items_center()
                        .gap_1p5()
                        .min_w_0()
                        .child(
                            div()
                                .size(px(8.0))
                                .rounded_full()
                                .bg(gpui_kit::rgb(color_hex)),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .truncate()
                                .child(author),
                        ),
                )
                .child(
                    div()
                        .px_1()
                        .rounded_xs()
                        .bg(props.tokens.pane_header_bg)
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(item.story_badge.clone()),
                ),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .child(kind_label),
                )
                .when(!item.snippet.is_empty(), |row| {
                    row.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .truncate()
                            .child(item.snippet.clone()),
                    )
                }),
        );

    let item_enabled = props.model.can_accept_all && !item.locked;
    let locked_tip = if item.locked {
        Some(cat.translate("disabledReason.reviewLockedChanges"))
    } else {
        props.model.disabled_reason.clone()
    };
    let on_accept = Rc::clone(&props.on_slot);
    let on_reject = Rc::clone(&props.on_slot);

    v_flex()
        .id(SharedString::from(format!("reviewing-change-card-{idx}")))
        .w_full()
        .p_2()
        .gap_1p5()
        .rounded_sm()
        .border_1()
        .border_color(border_color)
        .bg(bg_color)
        .child(clickable_body)
        .child(
            h_flex()
                .flex_row_dir(cx)
                .gap_1()
                .child(render_text_action_btn(
                    &format!("reviewing-accept-btn-{idx}"),
                    None,
                    cat.translate("review.accept"),
                    item_enabled,
                    locked_tip.as_deref(),
                    move |w, cx| {
                        on_accept("review.accept", Some(json!({ "groupId": gid.0 })), w, cx);
                    },
                ))
                .child(render_text_action_btn(
                    &format!("reviewing-reject-btn-{idx}"),
                    None,
                    cat.translate("review.reject"),
                    item_enabled,
                    locked_tip.as_deref(),
                    move |w, cx| {
                        on_reject("review.reject", Some(json!({ "groupId": gid.0 })), w, cx);
                    },
                )),
        )
        .into_any_element()
}

fn render_pane_notice_banner(message: String, tokens: ChromeUiTokens, cx: &App) -> AnyElement {
    div()
        .flex_none()
        .w_full()
        .px_2()
        .py_1p5()
        .border_b_1()
        .border_color(tokens.ribbon_border)
        .bg(tokens.ribbon_group_bg)
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(message)
        .into_any_element()
}

fn render_filter_chip<F>(
    id: &str,
    label: String,
    active: bool,
    dot_hex: Option<u32>,
    tokens: ChromeUiTokens,
    on_click: F,
    cx: &App,
) -> AnyElement
where
    F: Fn(&mut Window, &mut App) + 'static,
{
    div()
        .id(SharedString::from(id.to_owned()))
        .px_1p5()
        .py_0p5()
        .rounded_xs()
        .border_1()
        .border_color(if active {
            tokens.active_chip_border
        } else {
            tokens.ribbon_border
        })
        .bg(if active {
            tokens.active_chip_bg
        } else {
            tokens.ribbon_group_bg
        })
        .cursor_pointer()
        .on_click(move |_, window, cx| on_click(window, cx))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1()
                .when_some(dot_hex, |row, hex| {
                    row.child(div().size(px(6.0)).rounded_full().bg(gpui_kit::rgb(hex)))
                })
                .child(div().text_xs().child(label)),
        )
        .into_any_element()
}

fn render_slot_icon_button<F>(
    id: &'static str,
    icon: IconName,
    enabled_tip: String,
    slot: &rocx_commands::SlotState,
    on_click: F,
) -> AnyElement
where
    F: Fn(&mut Window, &mut App) + 'static,
{
    let tip = if slot.enabled || slot.disabled_reason.is_empty() {
        enabled_tip
    } else {
        slot.disabled_reason.clone()
    };
    Button::new(id)
        .icon(lucide_15_icon(icon))
        .xsmall()
        .ghost()
        .compact()
        .disabled(!slot.enabled)
        .tooltip(tip)
        .when(!slot.enabled, |b| b.opacity(0.5).cursor_not_allowed())
        .when(slot.enabled, |b| {
            b.on_click(move |_, w, cx| on_click(w, cx))
        })
        .into_any_element()
}

fn render_slot_label_button<F>(
    id: &'static str,
    label: String,
    slot: &rocx_commands::SlotState,
    fallback_tip: Option<&str>,
    on_click: F,
) -> AnyElement
where
    F: Fn(&mut Window, &mut App) + 'static,
{
    let tip = if slot.enabled {
        label.clone()
    } else if !slot.disabled_reason.is_empty() {
        slot.disabled_reason.clone()
    } else {
        fallback_tip.unwrap_or(&label).to_owned()
    };
    Button::new(id)
        .label(label)
        .xsmall()
        .outline()
        .disabled(!slot.enabled)
        .tooltip(tip)
        .when(!slot.enabled, |b| b.opacity(0.5).cursor_not_allowed())
        .when(slot.enabled, |b| {
            b.on_click(move |_, w, cx| on_click(w, cx))
        })
        .into_any_element()
}

fn render_text_action_btn<F>(
    id: &str,
    icon: Option<IconName>,
    label: String,
    enabled: bool,
    disabled_tip: Option<&str>,
    on_click: F,
) -> AnyElement
where
    F: Fn(&mut Window, &mut App) + 'static,
{
    let tip = if enabled {
        label.clone()
    } else {
        disabled_tip.unwrap_or(&label).to_owned()
    };
    Button::new(SharedString::from(id.to_owned()))
        .when_some(icon, |b, ic| b.icon(lucide_15_icon(ic)))
        .label(label)
        .xsmall()
        .outline()
        .disabled(!enabled)
        .tooltip(tip)
        .when(!enabled, |b| b.opacity(0.5).cursor_not_allowed())
        .when(enabled, |b| b.on_click(move |_, w, cx| on_click(w, cx)))
        .into_any_element()
}

fn project_comment_thread(
    thread: &CommentThread,
    active_comment_id: Option<&str>,
    author_colors: &BTreeMap<String, AuthorColorIndex>,
) -> CommentsPaneThreadItem {
    let replies = thread
        .replies
        .iter()
        .map(|reply| CommentsPaneReplyItem {
            comment_id: reply.id.clone(),
            author: reply.author.clone(),
            initials: reply.initials.clone(),
            date: reply.date.clone(),
            text: reply.text.clone(),
            color_index: if reply.author == thread.root.author {
                thread.author_color
            } else {
                author_colors
                    .get(&reply.author)
                    .copied()
                    .unwrap_or(thread.author_color)
            },
        })
        .collect();
    let active = active_comment_id.is_some_and(|cid| {
        thread.root.id == cid || thread.replies.iter().any(|reply| reply.id == cid)
    });

    CommentsPaneThreadItem {
        comment_id: thread.root.id.clone(),
        author: thread.root.author.clone(),
        initials: thread.root.initials.clone(),
        date: thread.root.date.clone(),
        text: thread.root.text.clone(),
        done: thread.done,
        color_index: thread.author_color,
        anchor_page: thread.anchor_page,
        anchor_y_pt: thread.anchor_y_pt,
        replies,
        active,
    }
}

fn can_execute_cmd(session: &EditorSession, name: &str) -> rocx_commands::CanExecuteState {
    let Ok(cmd_id) = CommandId::new(name) else {
        return rocx_commands::CanExecuteState {
            enabled: false,
            active: false,
            reason_key: Some("disabledReason.unavailable"),
            reason: catalog(session.locale()).translate("disabledReason.unavailable"),
        };
    };
    session.can_execute(&cmd_id)
}

fn disabled_reason_from(state: rocx_commands::CanExecuteState) -> Option<String> {
    if state.enabled || state.reason.trim().is_empty() {
        None
    } else {
        Some(state.reason)
    }
}

fn make_command_request(
    name: &str,
    params: serde_json::Value,
) -> Result<CommandRequest, EngineError> {
    Ok(CommandRequest::new(CommandId::new(name)?, params))
}

fn parse_numeric_id(raw: &str) -> (bool, u64) {
    raw.parse::<u64>()
        .map_or((true, u64::MAX), |num| (false, num))
}

fn display_author(raw: &str, cat: &Catalog) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        cat.translate("comments.unknown")
    } else {
        trimmed.to_owned()
    }
}

const fn rgba_to_hex(color: rocx_paint_ir::Rgba8) -> u32 {
    ((color.r as u32) << 16) | ((color.g as u32) << 8) | (color.b as u32)
}

const fn revision_kind_label_key(kind: RevisionKind) -> &'static str {
    match kind {
        RevisionKind::Insertion | RevisionKind::CustomXmlInsert => "review.inserted",
        RevisionKind::Deletion | RevisionKind::CustomXmlDelete => "review.deleted",
        RevisionKind::MoveFrom | RevisionKind::CustomXmlMoveFrom => "review.movedFrom",
        RevisionKind::MoveTo | RevisionKind::CustomXmlMoveTo => "review.movedTo",
        RevisionKind::FormatChange => "revisions.runPropertiesChanged",
        RevisionKind::NumberingChange => "revisions.structuralDetails.numberingInsert",
        RevisionKind::ParagraphMarkInsert => "revisions.paragraphMarkInserted",
        RevisionKind::ParagraphMarkDelete => "revisions.paragraphMarkDeleted",
        RevisionKind::TableRowInsert => "revisions.structuralDetails.rowInsert",
        RevisionKind::TableRowDelete => "revisions.structuralDetails.rowDelete",
        RevisionKind::TableCellInsert => "revisions.structuralDetails.cellInsert",
        RevisionKind::TableCellDelete => "revisions.structuralDetails.cellDelete",
        RevisionKind::TableCellMerge => "revisions.structuralDetails.cellMerge",
    }
}

fn story_badge_key(pkg: &OoxmlPackage, part_id: &PartId) -> &'static str {
    match story_scope_for_part_id(pkg, part_id) {
        Some(StoryScope::Body) => "navigation.goTo.groups.body",
        Some(StoryScope::HeaderFooter { ref rel_id }) => {
            let main_id = pkg.main_part_id();
            let is_footer = pkg
                .relationships()
                .for_owner(Some(main_id))
                .iter()
                .any(|rel| rel.id == *rel_id && rel.rel_type == REL_TYPE_FOOTER);
            if is_footer {
                "navigation.goTo.places.footer"
            } else {
                "navigation.goTo.places.header"
            }
        }
        Some(StoryScope::NotesPart {
            note_kind: NoteKind::Footnote,
        }) => "navigation.goTo.places.footnote",
        Some(StoryScope::NotesPart {
            note_kind: NoteKind::Endnote,
        }) => "navigation.goTo.places.endnote",
        Some(StoryScope::Comments) => "common.comment",
        None => {
            let key = part_name_key(part_id.as_str());
            if key.contains("footer") {
                "navigation.goTo.places.footer"
            } else if key.contains("header") {
                "navigation.goTo.places.header"
            } else if key.contains("footnote") {
                "navigation.goTo.places.footnote"
            } else if key.contains("endnote") {
                "navigation.goTo.places.endnote"
            } else if key.contains("comment") {
                "common.comment"
            } else {
                "navigation.goTo.groups.body"
            }
        }
    }
}

fn format_group_snippet(group: &ChangeGroup) -> String {
    let mut joined = String::new();
    for summary in group.atoms.iter().map(ChangeAtom::summary_text) {
        for word in summary.split_whitespace() {
            if !joined.is_empty() {
                joined.push(' ');
            }
            joined.push_str(word);
            if joined.chars().count() >= MAX_SNIPPET_CHARS {
                return truncate_chars_with_ellipsis(&joined, MAX_SNIPPET_CHARS);
            }
        }
    }
    joined
}

fn truncate_chars_with_ellipsis(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let keep = max_chars.saturating_sub(1);
    let mut out: String = text.chars().take(keep).collect();
    out.push('…');
    out
}

fn find_comment_anchor_in_layout(
    layout: &DocumentLayout,
    comment_id: &str,
) -> Option<(usize, f64)> {
    for page in layout.pages.iter() {
        for anchor in &page.comment_anchors {
            if anchor.comment_id == comment_id && anchor.anchor_y_pt.is_finite() {
                return Some((page.page_index, anchor.anchor_y_pt));
            }
        }
    }
    None
}

fn story_scope_for_part_id(pkg: &OoxmlPackage, part_id: &PartId) -> Option<StoryScope> {
    let target_key = part_name_key(part_id.as_str());
    let main_id = pkg.main_part_id();
    if target_key == part_name_key(main_id.as_str()) {
        return Some(StoryScope::Body);
    }
    for rel in pkg.relationships().for_owner(Some(main_id)) {
        let Some(target) = rel.resolved_target.as_ref() else {
            continue;
        };
        if rel.target_mode != TargetMode::Internal || part_name_key(target.as_str()) != target_key {
            continue;
        }
        match rel.rel_type.as_str() {
            REL_TYPE_HEADER | REL_TYPE_FOOTER => {
                return Some(StoryScope::HeaderFooter {
                    rel_id: rel.id.clone(),
                });
            }
            REL_TYPE_FOOTNOTES => {
                return Some(StoryScope::NotesPart {
                    note_kind: NoteKind::Footnote,
                });
            }
            REL_TYPE_ENDNOTES => {
                return Some(StoryScope::NotesPart {
                    note_kind: NoteKind::Endnote,
                });
            }
            REL_TYPE_COMMENTS => {
                return Some(StoryScope::Comments);
            }
            _ => {}
        }
    }
    match target_key.as_str() {
        "word/footnotes.xml" => Some(StoryScope::NotesPart {
            note_kind: NoteKind::Footnote,
        }),
        "word/endnotes.xml" => Some(StoryScope::NotesPart {
            note_kind: NoteKind::Endnote,
        }),
        "word/comments.xml" => Some(StoryScope::Comments),
        _ => None,
    }
}

fn move_selection_to_part_paragraph(
    session: &mut EditorSession,
    part_id: &PartId,
    paragraph_id: NodeId,
) {
    let Some(story) = story_scope_for_part_id(session.package(), part_id) else {
        return;
    };
    let pos = CaretPosition {
        part_id: part_id.clone(),
        paragraph_id,
        utf16_offset: 0,
    };
    let _ = session.set_selection(DocumentSelection::collapsed(story, pos));
}

fn find_group_paragraph(pkg: &OoxmlPackage, group: &ChangeGroup) -> Option<(PartId, NodeId)> {
    if let Some(found) = group
        .atoms
        .iter()
        .find_map(|atom| atom.paragraph_id.map(|pid| (atom.part_id.clone(), pid)))
    {
        return Some(found);
    }
    let part = pkg.part(&group.primary_part_id)?;
    if let Some(node) = find_element_in_part(part, group.primary_node_id)
        && let Some(pid) = first_paragraph_descendant(node, 0)
    {
        return Some((group.primary_part_id.clone(), pid));
    }
    first_paragraph_descendant(&part.root, 0).map(|pid| (group.primary_part_id.clone(), pid))
}

fn first_paragraph_descendant(elem: &OoxmlElement, depth: usize) -> Option<NodeId> {
    if depth > MAX_SCAN_DEPTH {
        return None;
    }
    if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
        return Some(elem.id);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(found) = first_paragraph_descendant(ce, depth + 1)
        {
            return Some(found);
        }
    }
    None
}

fn find_comment_anchor_paragraph(
    pkg: &OoxmlPackage,
    comment_id: &str,
    preferred_part: Option<&PartId>,
) -> Option<(PartId, NodeId)> {
    if let Some(pid) = preferred_part
        && let Some(part) = pkg.part(pid)
        && let Some(para_id) = find_comment_anchor_in_part(part, comment_id)
    {
        return Some((pid.clone(), para_id));
    }
    if let Some(para_id) = find_comment_anchor_in_part(pkg.main_part(), comment_id) {
        return Some((pkg.main_part_id().clone(), para_id));
    }
    for (part_id, part) in pkg.parts() {
        if part_id == pkg.main_part_id() || preferred_part == Some(part_id) {
            continue;
        }
        if let Some(para_id) = find_comment_anchor_in_part(part, comment_id) {
            return Some((part_id.clone(), para_id));
        }
    }
    None
}

fn find_comment_anchor_in_part(part: &OoxmlPart, comment_id: &str) -> Option<NodeId> {
    let mut stack = vec![(&part.root, None::<NodeId>, 0usize)];
    while let Some((elem, cur_para, depth)) = stack.pop() {
        if depth > MAX_SCAN_DEPTH {
            continue;
        }
        let next_para = if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
            Some(elem.id)
        } else {
            cur_para
        };
        if (elem.is_wml("commentRangeStart")
            || elem.is_wml("commentRangeEnd")
            || elem.is_wml("commentReference"))
            && elem.wml_attr("id") == Some(comment_id)
            && let Some(pid) = next_para
        {
            return Some(pid);
        }
        for child in elem.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push((ce, next_para, depth + 1));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rocx_commands::{CommandRequest, EditorSession, SessionConfig, execute_slot};
    use rocx_contracts::{AuthorIdentity, CommandId, MarkupViewMode, ResourceLimits};
    use rocx_i18n::{Locale, catalog};
    use rocx_store::{OoxmlAttribute, OoxmlElement, OoxmlPackage, PrefixTag, XmlNamespace};
    use serde_json::json;

    use super::{
        CommentsPaneModel, ReviewingPaneModel, all_review_pane_i18n_keys, create_comment_command,
        delete_comment_command, edit_comment_command, jump_to_comment, reply_comment_command,
        resolve_comment_command,
    };
    use crate::chrome_router::{ChromeActivationResult, HostChromeRouter, NoopChromeCallbacks};
    use crate::profile::{DesktopSettings, ProfilePaths};
    use crate::state::DocumentWindowState;
    use crate::ui::slot_widgets::{
        clear_reviewer_filter_payload, toggle_markup_category_payload,
        toggle_reviewer_filter_payload,
    };

    fn with_protection_mode(session: &EditorSession, edit_mode: &str) -> EditorSession {
        let mut pkg = session.package().clone();
        rocx_store::ensure_settings_part(&mut pkg).expect("settings part");
        let prot = OoxmlElement {
            id: rocx_contracts::NodeId(0),
            kind: rocx_store::NodeKind::Generic,
            prefix_tag: PrefixTag::W,
            namespace: XmlNamespace::Wml,
            local_name: Arc::from("documentProtection"),
            meta: None,
            attributes: Box::new([
                OoxmlAttribute::new(
                    XmlNamespace::Wml,
                    Arc::from("edit"),
                    Some(Arc::from("w")),
                    edit_mode,
                ),
                OoxmlAttribute::new(
                    XmlNamespace::Wml,
                    Arc::from("enforcement"),
                    Some(Arc::from("w")),
                    "1",
                ),
            ]),
            children: Box::new([]),
        };
        rocx_store::upsert_settings_element(&mut pkg, "documentProtection", Some(prot))
            .expect("upsert protection");
        let bytes = pkg.to_bytes().expect("serialize protected");
        let (reloaded, _) =
            OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("reload protected");
        EditorSession::from_package(reloaded, None, SessionConfig::default()).expect("session")
    }

    fn cmd(name: &str, params: serde_json::Value) -> CommandRequest {
        CommandRequest::new(CommandId::new(name).expect("valid command"), params)
    }

    #[test]
    fn comments_pane_model_and_actions_cover_crud_replies_resolve_and_protection() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        session.set_markup_mode(MarkupViewMode::AllMarkup);
        session
            .execute_command(cmd("edit.insertText", json!({ "text": "Target sentence" })))
            .expect("insert text");
        let _ = session.ensure_layout().expect("layout");
        let initial_layout = session.cached_layout().cloned();

        let empty_model = CommentsPaneModel::from_session(&session, initial_layout.as_deref());
        assert!(empty_model.threads.is_empty());
        assert!(
            empty_model.can_create && !empty_model.can_mutate_comments && !empty_model.can_navigate
        );
        assert_eq!(
            empty_model.disabled_reason.as_deref(),
            Some(
                catalog(Locale::En)
                    .translate("disabledReason.noComments")
                    .as_str()
            )
        );

        let (first_id, second_id) = create_two_anchored_comments(&mut session);
        assert_reply_edit_resolve_reopen(&mut session, &first_id);

        // Jumping updates active selection highlight and computes layout scroll target.
        let _ = session.ensure_layout().expect("layout before jump");
        assert!(jump_to_comment(&mut session, &second_id).is_some());
        let jumped_model =
            CommentsPaneModel::from_session(&session, session.cached_layout().map(Arc::as_ref));
        assert!(!jumped_model.threads[0].active && jumped_model.threads[1].active);

        assert_comment_protection_gating(&session);

        // Delete second thread and verify active state clears cleanly.
        session
            .execute_command(delete_comment_command(&second_id).expect("cmd"))
            .expect("delete second comment");
        let after_delete = CommentsPaneModel::from_session(&session, None);
        assert_eq!(after_delete.threads.len(), 1);
        assert_eq!(after_delete.threads[0].comment_id, first_id);
        assert!(after_delete.active_comment_id.is_none());
    }

    fn create_two_anchored_comments(session: &mut EditorSession) -> (String, String) {
        session
            .execute_command(create_comment_command("First review note").expect("cmd"))
            .expect("create first comment");
        session
            .execute_command(create_comment_command("Second review note").expect("cmd"))
            .expect("create second comment");
        let _ = session.ensure_layout().expect("layout after create");
        let model =
            CommentsPaneModel::from_session(session, session.cached_layout().map(Arc::as_ref));
        assert_eq!(model.threads.len(), 2);
        assert_eq!(model.threads[0].text, "First review note");
        assert_eq!(model.threads[1].text, "Second review note");
        assert_eq!(model.threads[0].anchor_page, Some(0));
        assert!(model.threads[0].anchor_y_pt.is_some());
        (
            model.threads[0].comment_id.clone(),
            model.threads[1].comment_id.clone(),
        )
    }

    fn assert_reply_edit_resolve_reopen(session: &mut EditorSession, first_id: &str) {
        session
            .execute_command(reply_comment_command(first_id, "Follow-up reply").expect("cmd"))
            .expect("reply");
        session
            .execute_command(edit_comment_command(first_id, "Updated first note").expect("cmd"))
            .expect("edit");
        session
            .execute_command(resolve_comment_command(first_id, true).expect("cmd"))
            .expect("resolve");
        let resolved_model = CommentsPaneModel::from_session(session, None);
        assert_eq!(resolved_model.threads[0].text, "Updated first note");
        assert_eq!(resolved_model.threads[0].replies.len(), 1);
        assert_eq!(resolved_model.threads[0].replies[0].text, "Follow-up reply");
        assert!(resolved_model.threads[0].done);

        session
            .execute_command(resolve_comment_command(first_id, false).expect("cmd"))
            .expect("reopen");
        assert!(!CommentsPaneModel::from_session(session, None).threads[0].done);
    }

    fn assert_comment_protection_gating(session: &EditorSession) {
        let comments_prot = with_protection_mode(session, "comments");
        let comments_model = CommentsPaneModel::from_session(&comments_prot, None);
        assert!(
            comments_model.can_create
                && comments_model.can_mutate_comments
                && comments_model.can_navigate
        );
        assert!(comments_model.disabled_reason.is_none());

        let readonly_prot = with_protection_mode(session, "readOnly");
        let readonly_model = CommentsPaneModel::from_session(&readonly_prot, None);
        assert!(!readonly_model.can_create && !readonly_model.can_mutate_comments);
        assert!(readonly_model.can_navigate);
        assert_eq!(
            readonly_model.disabled_reason.as_deref(),
            Some(
                catalog(Locale::En)
                    .translate("disabledReason.viewing")
                    .as_str()
            )
        );
    }

    #[test]
    fn reviewing_pane_model_filters_by_author_and_dispatches_accept_reject() {
        let dir =
            std::env::temp_dir().join(format!("rocx-review-pane-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let profile = ProfilePaths::from_root(dir.clone());
        let mut session = setup_two_author_tracked_session();

        let full_model = ReviewingPaneModel::from_session(&session);
        assert!(full_model.total_count >= 2 && full_model.visible_count == full_model.total_count);
        assert_eq!(
            full_model.reviewers,
            vec!["Alice".to_owned(), "Bob".to_owned()]
        );
        assert!(
            full_model.author_colors.contains_key("Alice")
                && full_model.author_colors.contains_key("Bob")
        );
        assert!(
            full_model.can_accept_all
                && full_model.can_reject_all
                && full_model.disabled_reason.is_none()
        );
        assert!(full_model.items.iter().all(|item| {
            !item.kind_label_key.is_empty() && !item.story_badge.is_empty() && !item.locked
        }));

        assert_author_and_category_filters(&mut session, full_model.total_count);
        assert_review_navigation_and_tracked_only(&mut session);
        assert_review_accept_reject_dispatch(session, profile);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn setup_two_author_tracked_session() -> EditorSession {
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        session
            .execute_command(cmd("edit.insertText", json!({ "text": "Base " })))
            .expect("base insert");
        session.set_markup_mode(MarkupViewMode::AllMarkup);
        execute_slot(&mut session, "review.track_changes", Some(json!(true)))
            .expect("enable track changes");

        session.set_author(AuthorIdentity {
            name: "Alice".to_owned(),
            initials: "AL".to_owned(),
        });
        session
            .execute_command(cmd("edit.selectAll", json!({})))
            .expect("select all");
        session
            .execute_command(cmd("text.bold", json!({ "enabled": true })))
            .expect("alice format");
        session
            .execute_command(cmd("edit.insertText", json!({ "text": "AliceEdit" })))
            .expect("alice insert");

        session.set_author(AuthorIdentity {
            name: "Bob".to_owned(),
            initials: "BO".to_owned(),
        });
        session
            .execute_command(cmd("edit.insertText", json!({ "text": "BobEdit" })))
            .expect("bob insert");
        session
    }

    fn assert_author_and_category_filters(session: &mut EditorSession, total_count: usize) {
        let hide_alice = toggle_reviewer_filter_payload(session.markup_filter(), "Alice");
        execute_slot(session, "review.show_markup", Some(hide_alice)).expect("hide Alice");
        let bob_only = ReviewingPaneModel::from_session(session);
        assert_eq!(bob_only.total_count, total_count);
        assert!(bob_only.visible_count >= 1 && bob_only.visible_count < bob_only.total_count);
        assert!(bob_only.items.iter().all(|i| i.author == "Bob"));

        execute_slot(
            session,
            "review.show_markup",
            Some(clear_reviewer_filter_payload()),
        )
        .expect("clear reviewer filter");
        let hide_ins_del =
            toggle_markup_category_payload(session.markup_filter(), "showInsertionsDeletions");
        execute_slot(session, "review.show_markup", Some(hide_ins_del)).expect("hide ins/del");
        let fmt_only = ReviewingPaneModel::from_session(session);
        assert!(fmt_only.visible_count >= 1 && fmt_only.visible_count < fmt_only.total_count);
        assert!(
            fmt_only
                .items
                .iter()
                .all(|i| i.kind_label_key == "revisions.runPropertiesChanged")
        );

        let show_ins_del =
            toggle_markup_category_payload(session.markup_filter(), "showInsertionsDeletions");
        execute_slot(session, "review.show_markup", Some(show_ins_del)).expect("show ins/del");
    }

    fn assert_review_navigation_and_tracked_only(session: &mut EditorSession) {
        session
            .execute_command(cmd("review.nextChange", json!({})))
            .expect("nextChange");
        let after_next = ReviewingPaneModel::from_session(session);
        assert_eq!(after_next.items.iter().filter(|i| i.active).count(), 1);
        let first_active = after_next
            .items
            .iter()
            .find(|i| i.active)
            .expect("active change")
            .group_id;

        session
            .execute_command(cmd("review.nextChange", json!({})))
            .expect("nextChange 2");
        session
            .execute_command(cmd("review.prevChange", json!({})))
            .expect("prevChange");
        assert_eq!(session.active_change_id(), Some(first_active));

        let tc_session = with_protection_mode(session, "trackedChanges");
        let tc_model = ReviewingPaneModel::from_session(&tc_session);
        assert!(!tc_model.can_accept_all && !tc_model.can_reject_all);
        assert_eq!(
            tc_model.disabled_reason.as_deref(),
            Some(
                catalog(Locale::En)
                    .translate("disabledReason.trackedOnly")
                    .as_str()
            )
        );
    }

    fn assert_review_accept_reject_dispatch(session: EditorSession, profile: ProfilePaths) {
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            DesktopSettings::default(),
            rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
            true,
        );
        let mut cb = NoopChromeCallbacks;
        let accept_gid = ReviewingPaneModel::from_session(&state.session).items[0].group_id;
        let res = HostChromeRouter::activate_slot(
            &mut state,
            "review.accept",
            Some(json!({ "groupId": accept_gid.0 })),
            &mut cb,
        );
        assert!(matches!(
            res,
            ChromeActivationResult::Executed { changed: true, .. }
        ));
        let reject_gid = ReviewingPaneModel::from_session(&state.session).items[0].group_id;
        let res_rej = HostChromeRouter::activate_slot(
            &mut state,
            "review.reject",
            Some(json!({ "groupId": reject_gid.0 })),
            &mut cb,
        );
        assert!(matches!(
            res_rej,
            ChromeActivationResult::Executed { changed: true, .. }
        ));
        if ReviewingPaneModel::from_session(&state.session).total_count > 0 {
            let res_all =
                HostChromeRouter::activate_slot(&mut state, "review.accept_all", None, &mut cb);
            assert!(matches!(
                res_all,
                ChromeActivationResult::Executed { changed: true, .. }
            ));
        }
        assert_eq!(
            ReviewingPaneModel::from_session(&state.session).total_count,
            0
        );
    }

    #[test]
    fn all_review_pane_i18n_keys_resolve_across_all_14_locales() {
        let keys = all_review_pane_i18n_keys();
        assert!(!keys.is_empty());
        for locale in Locale::ALL {
            let cat = catalog(locale);
            for &key in keys {
                assert!(
                    cat.get(key).is_some(),
                    "missing key `{key}` in locale {locale:?}"
                );
                if key == "review.replyCount" {
                    let formatted = cat
                        .format(key, &[("count", "2")])
                        .unwrap_or_else(|e| panic!("failed format `{key}` in {locale:?}: {e}"));
                    assert!(!formatted.trim().is_empty());
                } else {
                    let translated = cat.translate(key);
                    assert!(
                        !translated.starts_with("??") && !translated.trim().is_empty(),
                        "untranslated key `{key}` in locale {locale:?}: `{translated}`"
                    );
                }
            }
        }
    }

    #[test]
    fn comment_commands_and_jump_helpers_cover_valid_and_missing_targets() {
        assert_eq!(
            super::create_comment_command("Hello")
                .unwrap()
                .command
                .as_str(),
            "comment.create"
        );
        assert_eq!(
            super::reply_comment_command("1", "Reply")
                .unwrap()
                .command
                .as_str(),
            "comment.reply"
        );
        assert_eq!(
            super::edit_comment_command("1", "Edited")
                .unwrap()
                .command
                .as_str(),
            "comment.edit"
        );
        assert_eq!(
            super::resolve_comment_command("1", true)
                .unwrap()
                .command
                .as_str(),
            "comment.resolve"
        );
        assert_eq!(
            super::resolve_comment_command("1", false)
                .unwrap()
                .command
                .as_str(),
            "comment.reopen"
        );
        assert_eq!(
            super::delete_comment_command("1").unwrap().command.as_str(),
            "comment.delete"
        );

        let mut s = EditorSession::new_blank(SessionConfig::default()).unwrap();
        s.execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Commented text" }),
        ))
        .unwrap();
        s.execute_command(CommandRequest::new(
            CommandId::new("edit.selectAll").unwrap(),
            json!({}),
        ))
        .unwrap();
        let created = s
            .execute_command(super::create_comment_command("Note 1").unwrap())
            .unwrap();
        let cid = created.data["commentId"].as_str().unwrap().to_owned();
        let _ = s.ensure_layout();
        let jumped = super::jump_to_comment(&mut s, &cid);
        assert!(jumped.is_some());
        assert_eq!(
            super::jump_to_change_group(&mut s, rocx_contracts::RevisionChangeId(999_999)),
            None
        );
    }

    #[test]
    fn comment_pane_action_icons_resolve_and_load_from_assets() {
        use gpui_kit::AssetSource as _;
        use gpui_kit::assets::IconName;

        use super::CommentPaneAction;

        assert_eq!(
            CommentPaneAction::resolve_toggle(false),
            CommentPaneAction::Resolve
        );
        assert_eq!(
            CommentPaneAction::resolve_toggle(true),
            CommentPaneAction::Reopen
        );

        let expected = [
            (CommentPaneAction::Create, IconName::MessageSquarePlus),
            (CommentPaneAction::Reply, IconName::Reply),
            (CommentPaneAction::Edit, IconName::Pencil),
            (CommentPaneAction::Resolve, IconName::CircleCheck),
            (CommentPaneAction::Reopen, IconName::RotateCcw),
            (CommentPaneAction::Delete, IconName::Trash),
            (CommentPaneAction::SaveEdit, IconName::Check),
            (CommentPaneAction::Cancel, IconName::X),
        ];
        assert_eq!(expected.len(), CommentPaneAction::ALL.len());

        for (action, expected_icon) in expected {
            assert!(CommentPaneAction::ALL.contains(&action));
            assert_eq!(action.icon(), expected_icon);
            let path = crate::branding::lucide_icon_15px_path(action.icon());
            let bytes = crate::branding::RocxAssets
                .load(&path)
                .expect("load comment pane icon svg")
                .expect("comment pane icon svg present");
            let svg = std::str::from_utf8(&bytes).expect("utf8 svg");
            assert!(svg.contains("<svg"), "missing <svg for {action:?}");
            assert!(
                svg.contains("stroke-width=\"1.5\""),
                "missing 1.5px stroke width for {action:?}"
            );
        }
    }
}
