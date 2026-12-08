//! Threaded WordprocessingML comments service with cycle-safe hierarchy resolution and layout anchoring.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use rocx_contracts::{AuthorColorIndex, NodeId, PartId};
use rocx_layout::DocumentLayout;
use rocx_store::{
    CommentSummary, DocumentProtectionEdit, OoxmlPackage, StoryScope, TreeDocOp, TreePackageStore,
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rocx_contracts::{AuthorIdentity, MarkupFilter, MarkupViewMode, PartId, ResourceLimits};
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_store::{
        CONTENT_TYPE_COMMENTS, CONTENT_TYPE_COMMENTS_EXTENDED, CONTENT_TYPE_DOCUMENT_MAIN,
        CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        DocumentProtectionEdit, NodeKind, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
        REL_TYPE_COMMENTS, REL_TYPE_COMMENTS_EXTENDED, REL_TYPE_HEADER, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, TreePackageStore, W14_NS, W15_NS, WML_NS,
        ops::find_element_in_part, write_zip_deterministic,
    };

    use super::CommentService;
    use crate::authoring::TrackedAuthoringConfig;
    use crate::error::ReviewError;
    use crate::limits::{MAX_COMMENT_TEXT_BYTES, MAX_COMMENT_THREAD_DEPTH};

    fn cfg(name: &str) -> TrackedAuthoringConfig {
        TrackedAuthoringConfig {
            author: AuthorIdentity::new(name, None).unwrap(),
            date_override: Some("2026-11-22T09:55:00Z".to_owned()),
        }
    }

    fn build_pkg(body_xml: &str, settings_xml: &str, header_xml: Option<&str>) -> OoxmlPackage {
        let mut ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>"#
        );
        let mut doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>"#
        );
        if header_xml.is_some() {
            ct.push_str(&format!(
                r#"<Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/>"#
            ));
            doc_rels.push_str(&format!(
                r#"<Relationship Id="rId3" Type="{REL_TYPE_HEADER}" Target="header1.xml"/>"#
            ));
        }
        ct.push_str("</Types>");
        doc_rels.push_str("</Relationships>");
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_xml =
            format!(r#"<w:document xmlns:w="{WML_NS}"><w:body>{body_xml}</w:body></w:document>"#);
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}">{settings_xml}</w:settings>"#);
        let mut entries = vec![
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ];
        if let Some(hdr) = header_xml {
            entries.push(("word/header1.xml".to_owned(), hdr.as_bytes()));
        }
        let bytes = write_zip_deterministic(&entries).unwrap();
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .unwrap()
            .0
    }

    fn build_cyclic_comments_pkg() -> OoxmlPackage {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/><Override PartName="/word/commentsExtended.xml" ContentType="{CONTENT_TYPE_COMMENTS_EXTENDED}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/><Relationship Id="rId2" Type="{REL_TYPE_COMMENTS_EXTENDED}" Target="commentsExtended.xml"/></Relationships>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:commentRangeStart w:id="1"/><w:r><w:t>Cyclic</w:t></w:r><w:commentRangeEnd w:id="1"/><w:r><w:commentReference w:id="1"/><w:commentReference w:id="2"/></w:r></w:p></w:body></w:document>"#
        );
        let comments_xml = format!(
            r#"<w:comments xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}"><w:comment w:id="1" w:author="Alice"><w:p w14:paraId="0000000A"><w:r><w:t>First</w:t></w:r></w:p></w:comment><w:comment w:id="2" w:author="Bob"><w:p w14:paraId="0000000B"><w:r><w:t>Second</w:t></w:r></w:p></w:comment></w:comments>"#
        );
        let ext_xml = format!(
            r#"<w15:commentsEx xmlns:w15="{W15_NS}"><w15:commentEx w15:paraId="0000000A" w15:paraIdParent="0000000B" w15:done="0"/><w15:commentEx w15:paraId="0000000B" w15:paraIdParent="0000000A" w15:done="0"/></w15:commentsEx>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/comments.xml".to_owned(), comments_xml.as_bytes()),
            ("word/commentsExtended.xml".to_owned(), ext_xml.as_bytes()),
        ])
        .unwrap();
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .unwrap()
            .0
    }

    fn has_comment_markers(para: &rocx_store::OoxmlElement) -> bool {
        para.children.iter().any(|c| {
            c.as_element().is_some_and(|e| {
                matches!(
                    e.kind,
                    NodeKind::CommentRangeStart | NodeKind::CommentRangeEnd
                ) || e.children.iter().any(|rc| {
                    rc.as_element()
                        .is_some_and(|re| re.kind == NodeKind::CommentReference)
                })
            })
        })
    }

    fn verify_comment_lifecycle_and_undo(
        body_id: &PartId,
        hdr_id: &PartId,
        alice: &TrackedAuthoringConfig,
        bob: &TrackedAuthoringConfig,
    ) {
        let hdr_xml = format!(
            r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Header text</w:t></w:r></w:p></w:hdr>"#
        );
        let mut store = TreePackageStore::new(build_pkg(
            "<w:p><w:r><w:t>Hello world</w:t></w:r></w:p>",
            "",
            Some(&hdr_xml),
        ));
        let body_p = store.body().index().paragraphs()[0];
        let hdr_p = store.package().part(hdr_id).unwrap().root.children[0]
            .as_element()
            .unwrap()
            .id;

        let root_id =
            CommentService::create_comment(&mut store, body_id, body_p, 0, 5, "Root note", alice)
                .unwrap();
        let hdr_comment_id =
            CommentService::create_comment(&mut store, hdr_id, hdr_p, 0, 6, "Hdr note", bob)
                .unwrap();
        let reply_id =
            CommentService::reply_to_comment(&mut store, &root_id, "Reply 1", bob).unwrap();

        let threads_before = CommentService::list_threads(store.package(), None).unwrap();
        assert_eq!(threads_before.len(), 2);
        assert_eq!(threads_before[0].root.id, root_id);
        assert_eq!(threads_before[0].replies.len(), 1);
        assert_eq!(threads_before[0].replies[0].id, reply_id);
        assert_eq!(threads_before[0].anchored_part.as_ref(), Some(body_id));
        assert_eq!(threads_before[1].anchored_part.as_ref(), Some(hdr_id));
        let orig_para_id = threads_before[0].root.para_id.clone();
        assert!(orig_para_id.is_some());

        // Edit preserves w14:paraId so reply stays linked.
        CommentService::edit_comment(&mut store, &root_id, "Edited root").unwrap();
        let threads_edited = CommentService::list_threads(store.package(), None).unwrap();
        assert_eq!(threads_edited[0].root.text, "Edited root");
        assert_eq!(threads_edited[0].root.para_id, orig_para_id);
        assert_eq!(threads_edited[0].replies.len(), 1);

        // Resolve and reopen thread.
        CommentService::set_thread_done(&mut store, &root_id, true).unwrap();
        assert!(CommentService::list_threads(store.package(), None).unwrap()[0].done);
        CommentService::set_thread_done(&mut store, &root_id, false).unwrap();
        assert!(!CommentService::list_threads(store.package(), None).unwrap()[0].done);

        // Delete root cleans up root + reply + Body story markers while leaving Header intact.
        CommentService::delete_comment_or_thread(&mut store, &root_id).unwrap();
        let after_del = CommentService::list_threads(store.package(), None).unwrap();
        assert_eq!(after_del.len(), 1);
        assert_eq!(after_del[0].root.id, hdr_comment_id);
        assert!(!has_comment_markers(
            find_element_in_part(store.package().main_part(), body_p).unwrap()
        ));

        // Delete header thread cleans up header markers too, and undo restores them.
        CommentService::delete_comment_or_thread(&mut store, &hdr_comment_id).unwrap();
        assert!(
            CommentService::list_threads(store.package(), None)
                .unwrap()
                .is_empty()
        );
        assert!(!has_comment_markers(
            find_element_in_part(store.package().part(hdr_id).unwrap(), hdr_p).unwrap()
        ));
        assert!(store.undo().is_some());
        assert_eq!(
            CommentService::list_threads(store.package(), None)
                .unwrap()
                .len(),
            1
        );
        assert!(has_comment_markers(
            find_element_in_part(store.package().part(hdr_id).unwrap(), hdr_p).unwrap()
        ));
    }

    fn verify_comment_protection_and_limits(
        body_id: &PartId,
        alice: &TrackedAuthoringConfig,
        bob: &TrackedAuthoringConfig,
    ) {
        let mut c_store = TreePackageStore::new(build_pkg(
            "<w:p><w:r><w:t>Hello</w:t></w:r></w:p>",
            r#"<w:documentProtection w:edit="comments" w:enforcement="1"/>"#,
            None,
        ));
        let cp = c_store.body().index().paragraphs()[0];
        let cid = CommentService::create_comment(&mut c_store, body_id, cp, 0, 5, "Allowed", alice)
            .unwrap();
        let rid = CommentService::reply_to_comment(&mut c_store, &cid, "Rep", bob).unwrap();
        CommentService::edit_comment(&mut c_store, &cid, "Edited").unwrap();
        CommentService::set_thread_done(&mut c_store, &cid, true).unwrap();
        CommentService::delete_comment_or_thread(&mut c_store, &rid).unwrap();

        let mut ro_store = TreePackageStore::new(build_pkg(
            "<w:p><w:r><w:t>Hello</w:t></w:r></w:p>",
            r#"<w:documentProtection w:edit="readOnly" w:enforcement="1"/>"#,
            None,
        ));
        let rop = ro_store.body().index().paragraphs()[0];
        assert_eq!(
            CommentService::create_comment(&mut ro_store, body_id, rop, 0, 5, "Blocked", alice)
                .unwrap_err(),
            ReviewError::ProtectedDocument(DocumentProtectionEdit::ReadOnly)
        );

        let huge = "a".repeat(MAX_COMMENT_TEXT_BYTES + 1);
        assert!(matches!(
            CommentService::create_comment(&mut c_store, body_id, cp, 0, 5, &huge, alice),
            Err(ReviewError::ResourceLimitExceeded(_))
        ));
        assert!(matches!(
            CommentService::edit_comment(&mut c_store, &cid, &huge),
            Err(ReviewError::ResourceLimitExceeded(_))
        ));
        let mut parent = cid;
        for idx in 0..MAX_COMMENT_THREAD_DEPTH {
            parent = CommentService::reply_to_comment(
                &mut c_store,
                &parent,
                &format!("depth-{idx}"),
                bob,
            )
            .unwrap();
        }
        assert!(matches!(
            CommentService::reply_to_comment(&mut c_store, &parent, "too-deep", bob),
            Err(ReviewError::ResourceLimitExceeded(_))
        ));
    }

    fn verify_cyclic_comments_safety(bob: &TrackedAuthoringConfig) {
        let cyclic_pkg = build_cyclic_comments_pkg();
        let cyclic_threads = CommentService::list_threads(&cyclic_pkg, None).unwrap();
        assert_eq!(cyclic_threads.len(), 1);
        assert_eq!(cyclic_threads[0].root.id, "1");
        assert_eq!(cyclic_threads[0].replies.len(), 1);
        assert_eq!(cyclic_threads[0].replies[0].id, "2");

        let mut cyclic_store = TreePackageStore::new(cyclic_pkg);
        assert!(matches!(
            CommentService::reply_to_comment(&mut cyclic_store, "1", "Cycle reply", bob),
            Err(ReviewError::CycleDetected(_))
        ));
        assert!(matches!(
            CommentService::set_thread_done(&mut cyclic_store, "1", true),
            Err(ReviewError::CycleDetected(_))
        ));
    }

    #[test]
    fn comment_service_manages_threads_preserves_para_id_on_edit_and_breaks_parent_cycles() {
        let body_id = PartId::new("word/document.xml").unwrap();
        let hdr_id = PartId::new("word/header1.xml").unwrap();
        let alice = cfg("Alice");
        let bob = cfg("Bob");

        verify_comment_lifecycle_and_undo(&body_id, &hdr_id, &alice, &bob);
        verify_comment_protection_and_limits(&body_id, &alice, &bob);
        verify_cyclic_comments_safety(&bob);
    }

    #[test]
    fn comment_service_attaches_layout_page_and_y_anchors() {
        let body_id = PartId::new("word/document.xml").unwrap();
        let alice = cfg("Alice");
        let mut store = TreePackageStore::new(build_pkg(
            "<w:p><w:r><w:t>Commented line in page layout</w:t></w:r></w:p>",
            "",
            None,
        ));
        let p_id = store.body().index().paragraphs()[0];
        let cid = CommentService::create_comment(
            &mut store,
            &body_id,
            p_id,
            0,
            9,
            "Layout anchor check",
            &alice,
        )
        .unwrap();

        let reg = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let measurer = ShapedTextMeasurer::new(reg);
        let layout = layout_document_full(
            store.package(),
            &measurer,
            None,
            &LayoutOptions {
                markup_mode: MarkupViewMode::AllMarkup,
                markup_filter: MarkupFilter::default(),
                ..LayoutOptions::default()
            },
        )
        .unwrap();

        let threads = CommentService::list_threads(store.package(), Some(&layout)).unwrap();
        assert_eq!(threads.len(), 1);
        assert_eq!(threads[0].root.id, cid);
        assert_eq!(threads[0].anchor_page, Some(0));
        assert!(threads[0].anchor_y_pt.is_some());
        assert_eq!(
            threads[0].author_color,
            layout.pages[0].author_colors["Alice"]
        );
    }

    #[test]
    fn resolve_all_thread_roots_scales_linearly_on_10000_reversed_chain_and_cycle() {
        use rocx_store::CommentSummary;

        const N: usize = 10_000;
        let mut summaries = Vec::with_capacity(N + 4);
        // Reversed order: 10000 -> 9999 -> ... -> 1 -> None.
        for id in (1..=N).rev() {
            summaries.push(CommentSummary {
                id: id.to_string(),
                author: "Alice".to_owned(),
                initials: None,
                date: None,
                text: String::new(),
                para_id: Some(format!("{id:08X}")),
                parent_comment_id: (id > 1).then(|| (id - 1).to_string()),
                done: false,
                anchored_part: None,
            });
        }
        // Append a 4-node parent cycle at indices N..N+4.
        let cycle_ids = ["C0", "C1", "C2", "C3"];
        for (offset, cid) in cycle_ids.iter().enumerate() {
            let parent = cycle_ids[(offset + 1) % cycle_ids.len()];
            summaries.push(CommentSummary {
                id: (*cid).to_owned(),
                author: "Bob".to_owned(),
                initials: None,
                date: None,
                text: String::new(),
                para_id: Some(format!("F000000{offset}")),
                parent_comment_id: Some(parent.to_owned()),
                done: false,
                anchored_part: None,
            });
        }

        let index_by_id = super::build_id_index(&summaries);
        let roots = super::resolve_all_thread_roots(&summaries, &index_by_id);
        assert_eq!(roots.len(), N + 4);
        // Index N - 1 holds id "1" (the root of the 10,000-entry chain).
        let chain_root_idx = N - 1;
        assert!(roots[..N].iter().all(|&r| r == chain_root_idx));
        // Cycle component resolves deterministically to its minimum index (N).
        assert!(roots[N..].iter().all(|&r| r == N));
    }
}
