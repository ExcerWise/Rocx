//! Threaded WordprocessingML comments service with cycle-safe hierarchy resolution and layout anchoring.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use rocx_contracts::{AuthorColorIndex, NodeId, PartId};
use rocx_layout::DocumentLayout;
use rocx_store::{
    CommentMention, CommentReaction, CommentRichParagraph, CommentSummary, CommentTaskState,
    DocumentProtectionEdit, OoxmlPackage, StoryScope, TreeDocOp, TreePackageStore,
    allocate_unique_para_id, is_valid_xml_text, list_comments, read_document_protection,
};
use serde::{Deserialize, Serialize};

use crate::authoring::{
    TrackedAuthoringConfig, execute_story_op, resolve_timestamp, story_scope_for_part,
    validate_author_identity,
};
use crate::error::ReviewError;
use crate::inventory::resolve_author_colors;
use crate::limits::{MAX_COMMENT_TEXT_BYTES, MAX_COMMENT_THREAD_DEPTH, MAX_COMMENTS_PER_DOCUMENT};

/// Single comment entry within a [`CommentThread`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CommentEntry {
    /// Comment `w:id` string.
    pub id: String,
    /// Optional 8-hex uppercase `w14:paraId` linking replies and resolution state.
    pub para_id: Option<String>,
    /// Comment author display name (`w:author`).
    pub author: String,
    /// Optional author initials (`w:initials`).
    pub initials: Option<String>,
    /// Optional ISO-8601 UTC timestamp (`w:date`).
    pub date: Option<String>,
    /// Plain-text comment body.
    pub text: String,
    /// Durable 8-hex comment identifier from `word/commentsIds.xml`, if present.
    pub durable_id: Option<String>,
    /// Structured multi-paragraph rich body content.
    pub rich_paragraphs: Vec<CommentRichParagraph>,
    /// Structured `@mention` references inside this comment.
    pub mentions: Vec<CommentMention>,
    /// Modern comment task state (`w16cex`), if present.
    pub task: Option<CommentTaskState>,
    /// Modern comment reaction entries (`w16cex`/`w16se`).
    pub reactions: Vec<CommentReaction>,
}

/// Structured rich comment payload for [`CommentService::create_rich_comment`],
/// [`CommentService::reply_to_rich_comment`], and [`CommentService::edit_rich_comment`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RichCommentDraft {
    /// Structured multi-paragraph body content.
    pub paragraphs: Vec<CommentRichParagraph>,
    /// Structured `@mention` entries attached to this comment.
    pub mentions: Vec<CommentMention>,
    /// Optional Word comment task metadata (`w16cex`).
    pub task: Option<CommentTaskState>,
}

/// Anchor location for [`CommentService::create_rich_comment`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentAnchorSpec<'a> {
    /// Target story part (`word/document.xml`, header, footer, footnote, endnote).
    pub story: &'a PartId,
    /// Anchor paragraph [`NodeId`] in `story`.
    pub paragraph_id: NodeId,
    /// Inclusive UTF-16 start offset.
    pub start: usize,
    /// Exclusive UTF-16 end offset.
    pub end: usize,
}

/// Root comment plus ordered replies, resolution state, and optional page-layout anchor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommentThread {
    /// Root comment starting this thread.
    pub root: CommentEntry,
    /// Ordered descendant replies belonging to this thread.
    pub replies: Vec<CommentEntry>,
    /// Whether the thread is resolved (`w15:done="1"`).
    pub done: bool,
    /// Story part containing the comment's anchor markers, if present.
    pub anchored_part: Option<PartId>,
    /// Zero-based page index where the root anchor appears when layout is provided.
    pub anchor_page: Option<usize>,
    /// Vertical anchor coordinate in page points when layout is provided.
    pub anchor_y_pt: Option<f64>,
    /// Deterministic reviewer palette index for the root author.
    pub author_color: AuthorColorIndex,
}

/// Manages threaded WordprocessingML comments over `OoxmlPackage` and [`TreePackageStore`].
#[derive(Debug, Clone, Copy, Default)]
pub struct CommentService;

fn check_comment_write_protection(pkg: &OoxmlPackage) -> Result<(), ReviewError> {
    let prot = read_document_protection(pkg);
    if prot.enforced && prot.edit == DocumentProtectionEdit::ReadOnly {
        return Err(ReviewError::ProtectedDocument(
            DocumentProtectionEdit::ReadOnly,
        ));
    }
    Ok(())
}

fn validate_comment_text(text: &str) -> Result<(), ReviewError> {
    if !is_valid_xml_text(text) {
        return Err(ReviewError::InvalidInput(
            "comment text must contain valid XML 1.0 characters".to_owned(),
        ));
    }
    if text.len() > MAX_COMMENT_TEXT_BYTES {
        return Err(ReviewError::ResourceLimitExceeded(format!(
            "comment text exceeds {MAX_COMMENT_TEXT_BYTES} UTF-8 bytes"
        )));
    }
    Ok(())
}

fn build_id_index(summaries: &[CommentSummary]) -> BTreeMap<&str, usize> {
    let mut index_by_id = BTreeMap::new();
    for (idx, summary) in summaries.iter().enumerate() {
        index_by_id.entry(summary.id.as_str()).or_insert(idx);
    }
    index_by_id
}

fn allocate_next_comment_id(summaries: &[CommentSummary]) -> String {
    let max_numeric = summaries
        .iter()
        .filter_map(|s| s.id.parse::<u64>().ok())
        .max()
        .unwrap_or(0);
    max_numeric.saturating_add(1).to_string()
}

fn entry_from_summary(summary: &CommentSummary) -> CommentEntry {
    CommentEntry {
        id: summary.id.clone(),
        para_id: summary.para_id.clone(),
        author: summary.author.clone(),
        initials: summary.initials.clone(),
        date: summary.date.clone(),
        text: summary.text.clone(),
        durable_id: summary.durable_id.clone(),
        rich_paragraphs: summary.rich_paragraphs.clone(),
        mentions: summary.mentions.clone(),
        task: summary.task.clone(),
        reactions: summary.reactions.clone(),
    }
}

fn resolve_one_root(
    start: usize,
    summaries: &[CommentSummary],
    index_by_id: &BTreeMap<&str, usize>,
    in_trail: &mut [Option<usize>],
    resolved: &mut [Option<usize>],
) {
    let mut trail = Vec::new();
    let mut cur = start;
    let root = loop {
        if let Some(done_root) = resolved[cur] {
            break done_root;
        }
        if let Some(pos) = in_trail[cur] {
            break *trail[pos..].iter().min().unwrap_or(&start);
        }
        in_trail[cur] = Some(trail.len());
        trail.push(cur);
        let Some(next_idx) = summaries[cur]
            .parent_comment_id
            .as_deref()
            .and_then(|pid| index_by_id.get(pid).copied())
        else {
            break cur;
        };
        cur = next_idx;
    };
    for idx in trail {
        in_trail[idx] = None;
        resolved[idx] = Some(root);
    }
}

fn resolve_all_thread_roots(
    summaries: &[CommentSummary],
    index_by_id: &BTreeMap<&str, usize>,
) -> Vec<usize> {
    let mut resolved = vec![None; summaries.len()];
    let mut in_trail = vec![None; summaries.len()];
    for idx in 0..summaries.len() {
        if resolved[idx].is_none() {
            resolve_one_root(idx, summaries, index_by_id, &mut in_trail, &mut resolved);
        }
    }
    resolved
        .into_iter()
        .map(Option::unwrap_or_default)
        .collect()
}

fn build_anchor_map(layout: Option<&DocumentLayout>) -> BTreeMap<&str, (usize, f64)> {
    let mut anchors = BTreeMap::new();
    let Some(layout) = layout else {
        return anchors;
    };
    for page in layout.pages.iter() {
        for anchor in &page.comment_anchors {
            anchors
                .entry(anchor.comment_id.as_str())
                .or_insert((page.page_index, anchor.anchor_y_pt));
        }
    }
    anchors
}

fn ancestor_depth_checked(
    start: usize,
    summaries: &[CommentSummary],
    index_by_id: &BTreeMap<&str, usize>,
) -> Result<usize, ReviewError> {
    let mut visited = BTreeSet::new();
    let mut cur = start;
    let mut depth = 0usize;
    loop {
        if !visited.insert(cur) {
            return Err(ReviewError::CycleDetected(format!(
                "comment parent cycle detected at `{}`",
                summaries[cur].id
            )));
        }
        if depth >= MAX_COMMENT_THREAD_DEPTH {
            return Err(ReviewError::ResourceLimitExceeded(format!(
                "comment thread depth exceeds {MAX_COMMENT_THREAD_DEPTH}"
            )));
        }
        let Some(next_idx) = summaries[cur]
            .parent_comment_id
            .as_deref()
            .and_then(|pid| index_by_id.get(pid).copied())
        else {
            return Ok(depth);
        };
        depth += 1;
        cur = next_idx;
    }
}

fn find_checked_thread_root_index(
    start: usize,
    summaries: &[CommentSummary],
    index_by_id: &BTreeMap<&str, usize>,
) -> Result<usize, ReviewError> {
    let mut visited = BTreeSet::new();
    let mut cur = start;
    loop {
        if !visited.insert(cur) {
            return Err(ReviewError::CycleDetected(format!(
                "comment parent cycle detected at `{}`",
                summaries[cur].id
            )));
        }
        let Some(next_idx) = summaries[cur]
            .parent_comment_id
            .as_deref()
            .and_then(|pid| index_by_id.get(pid).copied())
        else {
            return Ok(cur);
        };
        cur = next_idx;
    }
}

impl CommentService {
    /// Lists threaded comments in `pkg`, resolving `w15:paraIdParent` safely without loops
    /// and enriching page/Y anchors from `layout` when provided.
    pub fn list_threads(
        pkg: &OoxmlPackage,
        layout: Option<&DocumentLayout>,
    ) -> Result<Vec<CommentThread>, ReviewError> {
        let summaries = list_comments(pkg);
        if summaries.len() > MAX_COMMENTS_PER_DOCUMENT {
            return Err(ReviewError::ResourceLimitExceeded(format!(
                "comment count exceeds limit of {MAX_COMMENTS_PER_DOCUMENT}"
            )));
        }
        if summaries.is_empty() {
            return Ok(Vec::new());
        }

        let index_by_id = build_id_index(&summaries);
        let roots = resolve_all_thread_roots(&summaries, &index_by_id);
        let mut children_by_root: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (idx, &root_idx) in roots.iter().enumerate() {
            if idx != root_idx {
                children_by_root.entry(root_idx).or_default().push(idx);
            }
        }

        let authors: BTreeSet<String> = summaries.iter().map(|s| s.author.clone()).collect();
        let author_colors = resolve_author_colors(pkg, &authors);
        let anchor_map = build_anchor_map(layout);

        let mut threads = Vec::new();
        for (idx, summary) in summaries.iter().enumerate() {
            if roots[idx] != idx {
                continue;
            }
            let replies = children_by_root
                .remove(&idx)
                .unwrap_or_default()
                .into_iter()
                .map(|child_idx| entry_from_summary(&summaries[child_idx]))
                .collect();
            let (anchor_page, anchor_y_pt) = anchor_map
                .get(summary.id.as_str())
                .copied()
                .map_or((None, None), |(page, y)| (Some(page), Some(y)));
            let author_color = author_colors
                .get(&summary.author)
                .copied()
                .unwrap_or_default();
            threads.push(CommentThread {
                root: entry_from_summary(summary),
                replies,
                done: summary.done,
                anchored_part: summary.anchored_part.clone(),
                anchor_page,
                anchor_y_pt,
                author_color,
            });
        }
        Ok(threads)
    }

    /// Creates a root comment anchored on UTF-16 `[start, end)` of `paragraph_id` in `story`.
    pub fn create_comment(
        store: &mut TreePackageStore,
        story: &PartId,
        paragraph_id: NodeId,
        start: usize,
        end: usize,
        text: &str,
        cfg: &TrackedAuthoringConfig,
    ) -> Result<String, ReviewError> {
        check_comment_write_protection(store.package())?;
        validate_author_identity(&cfg.author)?;
        validate_comment_text(text)?;
        let date = resolve_timestamp(cfg.date_override.as_deref())?;

        let pkg = store.package();
        let scope = story_scope_for_part(pkg, story)?;
        let summaries = list_comments(pkg);
        if summaries.len() >= MAX_COMMENTS_PER_DOCUMENT {
            return Err(ReviewError::ResourceLimitExceeded(format!(
                "comment count reached limit of {MAX_COMMENTS_PER_DOCUMENT}"
            )));
        }

        let comment_id = allocate_next_comment_id(&summaries);
        let para_id = allocate_unique_para_id(pkg)?;
        let op = TreeDocOp::CreateComment {
            comment_id: comment_id.clone(),
            para_id,
            author: cfg.author.name.clone(),
            initials: cfg.author.initials.clone(),
            date,
            text: text.to_owned(),
            anchor_paragraph_id: paragraph_id,
            start,
            end,
        };
        execute_story_op(store, scope, op)?;
        Ok(comment_id)
    }

    /// Appends a reply comment under `parent_comment_id`.
    pub fn reply_to_comment(
        store: &mut TreePackageStore,
        parent_comment_id: &str,
        text: &str,
        cfg: &TrackedAuthoringConfig,
    ) -> Result<String, ReviewError> {
        check_comment_write_protection(store.package())?;
        validate_author_identity(&cfg.author)?;
        validate_comment_text(text)?;
        let date = resolve_timestamp(cfg.date_override.as_deref())?;

        let pkg = store.package();
        let summaries = list_comments(pkg);
        if summaries.len() >= MAX_COMMENTS_PER_DOCUMENT {
            return Err(ReviewError::ResourceLimitExceeded(format!(
                "comment count reached limit of {MAX_COMMENTS_PER_DOCUMENT}"
            )));
        }
        let index_by_id = build_id_index(&summaries);
        let parent_idx = index_by_id
            .get(parent_comment_id)
            .copied()
            .ok_or_else(|| ReviewError::CommentNotFound(parent_comment_id.to_owned()))?;
        let _depth = ancestor_depth_checked(parent_idx, &summaries, &index_by_id)?;
        let parent_para_id = summaries[parent_idx].para_id.clone().ok_or_else(|| {
            ReviewError::InvalidInput(format!("comment `{parent_comment_id}` lacks w14:paraId"))
        })?;

        let comment_id = allocate_next_comment_id(&summaries);
        let para_id = allocate_unique_para_id(pkg)?;
        let op = TreeDocOp::ReplyToComment {
            comment_id: comment_id.clone(),
            para_id,
            parent_para_id,
            author: cfg.author.name.clone(),
            initials: cfg.author.initials.clone(),
            date,
            text: text.to_owned(),
        };
        execute_story_op(store, StoryScope::Body, op)?;
        Ok(comment_id)
    }

    /// Updates the plain text of `comment_id` while preserving its `w14:paraId`.
    pub fn edit_comment(
        store: &mut TreePackageStore,
        comment_id: &str,
        text: &str,
    ) -> Result<(), ReviewError> {
        check_comment_write_protection(store.package())?;
        validate_comment_text(text)?;
        let summaries = list_comments(store.package());
        if !summaries.iter().any(|s| s.id == comment_id) {
            return Err(ReviewError::CommentNotFound(comment_id.to_owned()));
        }
        execute_story_op(
            store,
            StoryScope::Body,
            TreeDocOp::EditCommentText {
                comment_id: comment_id.to_owned(),
                text: text.to_owned(),
            },
        )
    }

    /// Marks the thread containing `root_comment_id` resolved (`done == true`) or open (`false`).
    pub fn set_thread_done(
        store: &mut TreePackageStore,
        root_comment_id: &str,
        done: bool,
    ) -> Result<(), ReviewError> {
        check_comment_write_protection(store.package())?;
        let summaries = list_comments(store.package());
        let index_by_id = build_id_index(&summaries);
        let start_idx = index_by_id
            .get(root_comment_id)
            .copied()
            .ok_or_else(|| ReviewError::CommentNotFound(root_comment_id.to_owned()))?;
        let root_idx = find_checked_thread_root_index(start_idx, &summaries, &index_by_id)?;
        let target_id = &summaries[root_idx].id;
        let para_id = summaries[root_idx].para_id.clone().ok_or_else(|| {
            ReviewError::InvalidInput(format!("comment `{target_id}` lacks w14:paraId"))
        })?;
        execute_story_op(
            store,
            StoryScope::Body,
            TreeDocOp::SetCommentDone { para_id, done },
        )
    }

    /// Deletes `comment_id` along with any descendant replies and story anchor markers.
    pub fn delete_comment_or_thread(
        store: &mut TreePackageStore,
        comment_id: &str,
    ) -> Result<(), ReviewError> {
        check_comment_write_protection(store.package())?;
        let summaries = list_comments(store.package());
        if !summaries.iter().any(|s| s.id == comment_id) {
            return Err(ReviewError::CommentNotFound(comment_id.to_owned()));
        }

        let mut children_by_parent: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for summary in &summaries {
            if let Some(parent_id) = summary.parent_comment_id.as_deref() {
                children_by_parent
                    .entry(parent_id)
                    .or_default()
                    .push(summary.id.as_str());
            }
        }

        let mut to_delete = BTreeSet::new();
        let mut queue = VecDeque::new();
        to_delete.insert(comment_id.to_owned());
        queue.push_back(comment_id);
        while let Some(cur_id) = queue.pop_front() {
            if let Some(children) = children_by_parent.get(cur_id) {
                for &child_id in children {
                    if to_delete.insert(child_id.to_owned()) {
                        queue.push_back(child_id);
                    }
                }
            }
        }

        execute_story_op(
            store,
            StoryScope::Body,
            TreeDocOp::DeleteCommentThread {
                comment_ids: to_delete,
            },
        )
    }

    /// Creates a rich multi-paragraph comment with optional `@mentions` and task state.
    pub fn create_rich_comment(
        store: &mut TreePackageStore,
        anchor: &CommentAnchorSpec<'_>,
        draft: RichCommentDraft,
        cfg: &TrackedAuthoringConfig,
    ) -> Result<String, ReviewError> {
        check_comment_write_protection(store.package())?;
        validate_author_identity(&cfg.author)?;
        validate_rich_draft_bytes(&draft)?;
        let date = resolve_timestamp(cfg.date_override.as_deref())?;

        let pkg = store.package();
        let scope = story_scope_for_part(pkg, anchor.story)?;
        let summaries = list_comments(pkg);
        if summaries.len() >= MAX_COMMENTS_PER_DOCUMENT {
            return Err(ReviewError::ResourceLimitExceeded(format!(
                "comment count reached limit of {MAX_COMMENTS_PER_DOCUMENT}"
            )));
        }

        let comment_id = allocate_next_comment_id(&summaries);
        let para_id = allocate_unique_para_id(pkg)?;
        let op = TreeDocOp::CreateRichComment {
            comment_id: comment_id.clone(),
            para_id,
            author: cfg.author.name.clone(),
            initials: cfg.author.initials.clone(),
            date,
            paragraphs: draft.paragraphs,
            mentions: draft.mentions,
            task: draft.task,
            anchor_paragraph_id: anchor.paragraph_id,
            start: anchor.start,
            end: anchor.end,
        };
        execute_story_op(store, scope, op)?;
        Ok(comment_id)
    }

    /// Appends a rich multi-paragraph reply comment under `parent_comment_id`.
    pub fn reply_to_rich_comment(
        store: &mut TreePackageStore,
        parent_comment_id: &str,
        draft: RichCommentDraft,
        cfg: &TrackedAuthoringConfig,
    ) -> Result<String, ReviewError> {
        check_comment_write_protection(store.package())?;
        validate_author_identity(&cfg.author)?;
        validate_rich_draft_bytes(&draft)?;
        let date = resolve_timestamp(cfg.date_override.as_deref())?;

        let pkg = store.package();
        let summaries = list_comments(pkg);
        if summaries.len() >= MAX_COMMENTS_PER_DOCUMENT {
            return Err(ReviewError::ResourceLimitExceeded(format!(
                "comment count reached limit of {MAX_COMMENTS_PER_DOCUMENT}"
            )));
        }
        let index_by_id = build_id_index(&summaries);
        let parent_idx = index_by_id
            .get(parent_comment_id)
            .copied()
            .ok_or_else(|| ReviewError::CommentNotFound(parent_comment_id.to_owned()))?;
        let _depth = ancestor_depth_checked(parent_idx, &summaries, &index_by_id)?;
        let parent_para_id = summaries[parent_idx].para_id.clone().ok_or_else(|| {
            ReviewError::InvalidInput(format!("comment `{parent_comment_id}` lacks w14:paraId"))
        })?;

        let comment_id = allocate_next_comment_id(&summaries);
        let para_id = allocate_unique_para_id(pkg)?;
        let op = TreeDocOp::ReplyToRichComment {
            comment_id: comment_id.clone(),
            para_id,
            parent_para_id,
            author: cfg.author.name.clone(),
            initials: cfg.author.initials.clone(),
            date,
            paragraphs: draft.paragraphs,
            mentions: draft.mentions,
            task: draft.task,
        };
        execute_story_op(store, StoryScope::Body, op)?;
        Ok(comment_id)
    }

    /// Replaces the rich formatted body of `comment_id` while preserving its `w14:paraId`.
    pub fn edit_rich_comment(
        store: &mut TreePackageStore,
        comment_id: &str,
        paragraphs: Vec<CommentRichParagraph>,
        mentions: Vec<CommentMention>,
    ) -> Result<(), ReviewError> {
        check_comment_write_protection(store.package())?;
        let draft = RichCommentDraft {
            paragraphs,
            mentions,
            task: None,
        };
        validate_rich_draft_bytes(&draft)?;
        let summaries = list_comments(store.package());
        if !summaries.iter().any(|s| s.id == comment_id) {
            return Err(ReviewError::CommentNotFound(comment_id.to_owned()));
        }
        execute_story_op(
            store,
            StoryScope::Body,
            TreeDocOp::EditRichComment {
                comment_id: comment_id.to_owned(),
                paragraphs: draft.paragraphs,
                mentions: draft.mentions,
            },
        )
    }

    /// Sets or clears task metadata (`w16cex`) on `comment_id`.
    pub fn set_comment_task(
        store: &mut TreePackageStore,
        comment_id: &str,
        task: Option<CommentTaskState>,
    ) -> Result<(), ReviewError> {
        check_comment_write_protection(store.package())?;
        let para_id = require_comment_para_id(store.package(), comment_id)?;
        execute_story_op(
            store,
            StoryScope::Body,
            TreeDocOp::SetCommentTask { para_id, task },
        )
    }

    /// Adds or updates a reaction (`w16cex`) on `comment_id`.
    pub fn add_comment_reaction(
        store: &mut TreePackageStore,
        comment_id: &str,
        reaction: CommentReaction,
    ) -> Result<(), ReviewError> {
        check_comment_write_protection(store.package())?;
        let para_id = require_comment_para_id(store.package(), comment_id)?;
        execute_story_op(
            store,
            StoryScope::Body,
            TreeDocOp::AddCommentReaction { para_id, reaction },
        )
    }

    /// Removes a reaction matching `(reaction_type, author)` from `comment_id`.
    pub fn remove_comment_reaction(
        store: &mut TreePackageStore,
        comment_id: &str,
        reaction_type: &str,
        author: &str,
    ) -> Result<(), ReviewError> {
        check_comment_write_protection(store.package())?;
        let para_id = require_comment_para_id(store.package(), comment_id)?;
        execute_story_op(
            store,
            StoryScope::Body,
            TreeDocOp::RemoveCommentReaction {
                para_id,
                reaction_type: reaction_type.to_owned(),
                author: author.to_owned(),
            },
        )
    }

    /// Returns all `@mentions` found across comments in `pkg`.
    #[must_use]
    pub fn list_mentions(pkg: &OoxmlPackage) -> Vec<(String, CommentMention)> {
        let mut out = Vec::new();
        for summary in list_comments(pkg) {
            for m in summary.mentions {
                out.push((summary.id.clone(), m));
            }
        }
        out
    }
}

fn validate_rich_draft_bytes(draft: &RichCommentDraft) -> Result<(), ReviewError> {
    let mut total_bytes = 0usize;
    for p in &draft.paragraphs {
        for s in &p.spans {
            if !is_valid_xml_text(&s.text) {
                return Err(ReviewError::InvalidInput(
                    "comment text must contain valid XML 1.0 characters".to_owned(),
                ));
            }
            total_bytes = total_bytes.saturating_add(s.text.len());
            if total_bytes > MAX_COMMENT_TEXT_BYTES {
                return Err(ReviewError::ResourceLimitExceeded(format!(
                    "comment text exceeds {MAX_COMMENT_TEXT_BYTES} UTF-8 bytes"
                )));
            }
        }
    }
    Ok(())
}

fn require_comment_para_id(pkg: &OoxmlPackage, comment_id: &str) -> Result<String, ReviewError> {
    let summaries = list_comments(pkg);
    let summary = summaries
        .into_iter()
        .find(|s| s.id == comment_id)
        .ok_or_else(|| ReviewError::CommentNotFound(comment_id.to_owned()))?;
    summary.para_id.ok_or_else(|| {
        ReviewError::InvalidInput(format!("comment `{comment_id}` lacks w14:paraId"))
    })
}

#[cfg(test)]
mod tests;
