use super::{
    ActiveRevisionMark, Arc, BTreeMap, BTreeSet, CommentSummary, MAX_INLINE_DEPTH,
    MAX_VALID_PARA_ID, MarkupFilter, MarkupParagraphProjection, MarkupViewMode, NodeKind,
    OoxmlElement, OoxmlNode, OoxmlPackage, ProjectionState, RevisionKind, StoreError, W16CID_NS,
    XmlNamespace, collect_comment_anchor_parts, comments_part_of, extract_comment_rich_body,
    is_cell_or_numbering_revision, is_custom_xml_range_marker, is_custom_xml_range_start,
    is_property_container, is_property_revision_element, is_transparent_generic_inline,
    read_comment_numbering_defs, read_comments_extended, read_comments_extensible,
    read_comments_ids, record_mention_if_absent, resolve_comment_hyperlinks,
};

/// Lists all comments in `pkg` in authored order.
#[must_use]
pub fn list_comments(pkg: &OoxmlPackage) -> Vec<CommentSummary> {
    let Some(comments_part) = comments_part_of(pkg) else {
        return Vec::new();
    };
    let ext_map = read_comments_extended(pkg, &comments_part.part_id);
    let ids_map = read_comments_ids(pkg, &comments_part.part_id);
    let cex_map = read_comments_extensible(pkg, &comments_part.part_id);
    let hyperlink_map = resolve_comment_hyperlinks(pkg, &comments_part.part_id);
    let numbering = read_comment_numbering_defs(pkg);
    let anchor_parts = collect_comment_anchor_parts(pkg, &comments_part.part_id);
    let w16cid_ns = XmlNamespace::from_uri(W16CID_NS);

    let mut raw_comments = Vec::new();
    let mut id_by_para_id = BTreeMap::new();
    let mut id_by_durable_id = BTreeMap::new();

    for child in &comments_part.root.children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        if elem.kind != NodeKind::Comment {
            continue;
        }
        let Some(id) = elem.wml_attr("id") else {
            continue;
        };
        let (rich_paragraphs, mentions, last_para_id, text) =
            extract_comment_rich_body(elem, &hyperlink_map, &numbering);
        let durable_info = last_para_id.as_ref().and_then(|pid| ids_map.get(pid));
        let durable_id = durable_info.map(|(did, _)| did.clone());
        let ids_parent = durable_info.and_then(|(_, parent)| parent.clone());

        if let Some(ref pid) = last_para_id {
            id_by_para_id.insert(pid.clone(), id.to_owned());
        }
        if let Some(ref did) = durable_id {
            id_by_durable_id.insert(did.clone(), id.to_owned());
        }
        let direct_parent = elem
            .attr(&w16cid_ns, "parentId")
            .filter(|&p| p != id)
            .map(str::to_owned);

        raw_comments.push((
            elem,
            id.to_owned(),
            text,
            last_para_id,
            direct_parent,
            durable_id,
            ids_parent,
            rich_paragraphs,
            mentions,
        ));
    }

    raw_comments
        .into_iter()
        .map(
            |(
                elem,
                id,
                text,
                para_id,
                direct_parent,
                durable_id,
                ids_parent,
                rich_paragraphs,
                mut mentions,
            )| {
                let ext = para_id.as_ref().and_then(|pid| ext_map.get(pid));
                let cex = durable_id.as_ref().and_then(|did| cex_map.get(did));
                let parent_comment_id = direct_parent
                    .or_else(|| {
                        ext.and_then(|e| e.parent_para_id.as_ref())
                            .and_then(|ppid| id_by_para_id.get(ppid))
                            .filter(|&pid| pid != &id)
                            .cloned()
                    })
                    .or_else(|| {
                        ids_parent.as_ref().and_then(|pref| {
                            id_by_durable_id
                                .get(pref)
                                .or_else(|| id_by_para_id.get(pref))
                                .filter(|&pid| pid != &id)
                                .cloned()
                        })
                    });
                let (task, reactions) = if let Some(c) = cex {
                    for m in &c.mentions {
                        record_mention_if_absent(&mut mentions, m.clone());
                    }
                    (c.task.clone(), c.reactions.clone())
                } else {
                    (None, Vec::new())
                };
                CommentSummary {
                    anchored_part: anchor_parts.get(&id).cloned(),
                    id,
                    author: elem.wml_attr("author").unwrap_or("").to_owned(),
                    initials: elem.wml_attr("initials").map(str::to_owned),
                    date: elem.wml_attr("date").map(str::to_owned),
                    text,
                    para_id,
                    parent_comment_id,
                    done: ext.is_some_and(|e| e.done),
                    durable_id,
                    rich_paragraphs,
                    mentions,
                    task,
                    reactions,
                }
            },
        )
        .collect()
}

pub(super) fn is_revision_id_carrier(elem: &OoxmlElement) -> bool {
    elem.kind.is_content_revision_kind()
        || matches!(
            elem.kind,
            NodeKind::Comment
                | NodeKind::MoveFromRangeStart
                | NodeKind::MoveFromRangeEnd
                | NodeKind::MoveToRangeStart
                | NodeKind::MoveToRangeEnd
        )
        || is_property_revision_element(elem)
        || is_cell_or_numbering_revision(elem)
        || is_custom_xml_range_marker(elem)
        || (elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "ins" | "del" | "moveFrom" | "moveTo" | "comment"
            ))
}

/// Allocates the next non-negative unused revision identifier across all story parts and `comments.xml`.
pub fn allocate_next_revision_id(pkg: &OoxmlPackage) -> Result<i64, StoreError> {
    let mut max_id = 0i64;
    let mut stack = Vec::new();
    for (part_id, part) in pkg.parts() {
        if part_id.as_str().ends_with(".rels") {
            continue;
        }
        stack.push(part.root.as_ref());
        while let Some(elem) = stack.pop() {
            if is_revision_id_carrier(elem)
                && let Some(raw_id) = elem.wml_attr("id")
                && let Ok(parsed) = raw_id.trim().parse::<i64>()
                && parsed > max_id
            {
                max_id = parsed;
            }
            for child in &elem.children {
                if let Some(child_elem) = child.as_element() {
                    stack.push(child_elem.as_ref());
                }
            }
        }
    }
    max_id
        .checked_add(1)
        .ok_or_else(|| StoreError::InvalidArgs("revision ID overflow at i64::MAX".to_owned()))
}

pub(super) fn record_para_id_attr(
    val: Option<&str>,
    used_hex: &mut BTreeSet<String>,
    max_small_id: &mut u32,
) {
    let Some(raw) = val else {
        return;
    };
    let upper = raw.trim().to_ascii_uppercase();
    if upper.len() == 8 && upper.bytes().all(|b| b.is_ascii_hexdigit()) {
        if let Ok(parsed) = u32::from_str_radix(&upper, 16)
            && parsed <= MAX_VALID_PARA_ID
            && parsed > *max_small_id
        {
            *max_small_id = parsed;
        }
        used_hex.insert(upper);
    }
}

/// Allocates a deterministic unused 8-character uppercase hexadecimal `w14:paraId`.
pub fn allocate_unique_para_id(pkg: &OoxmlPackage) -> Result<String, StoreError> {
    let mut used_hex = BTreeSet::new();
    let mut max_small_id = 0u32;
    let mut stack = Vec::new();

    for (part_id, part) in pkg.parts() {
        if part_id.as_str().ends_with(".rels") {
            continue;
        }
        stack.push(part.root.as_ref());
        while let Some(elem) = stack.pop() {
            record_para_id_attr(
                elem.attr(&XmlNamespace::W14, "paraId"),
                &mut used_hex,
                &mut max_small_id,
            );
            record_para_id_attr(
                elem.attr(&XmlNamespace::W15, "paraId"),
                &mut used_hex,
                &mut max_small_id,
            );
            record_para_id_attr(
                elem.attr(&XmlNamespace::W15, "paraIdParent"),
                &mut used_hex,
                &mut max_small_id,
            );
            for child in &elem.children {
                if let Some(child_elem) = child.as_element() {
                    stack.push(child_elem.as_ref());
                }
            }
        }
    }

    let start = if max_small_id < MAX_VALID_PARA_ID {
        max_small_id + 1
    } else {
        1
    };
    for candidate in (start..=MAX_VALID_PARA_ID).chain(1..start) {
        let formatted = format!("{candidate:08X}");
        if !used_hex.contains(&formatted) {
            return Ok(formatted);
        }
    }
    Err(StoreError::InvalidArgs(
        "no available 8-hex w14:paraId values remain".to_owned(),
    ))
}

pub(super) fn collect_comment_markers_only(
    elem: &OoxmlElement,
    depth: usize,
    state: &mut ProjectionState<'_>,
) {
    if !state.filter.show_comments || depth > MAX_INLINE_DEPTH || elem.is_wml("txbxContent") {
        return;
    }
    state.handle_comment_marker(elem);
    for child in &elem.children {
        if let Some(child_elem) = child.as_element() {
            collect_comment_markers_only(child_elem, depth + 1, state);
        }
    }
}

pub(super) fn elem_is_ins(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::RevisionInsert || (elem.kind == NodeKind::Generic && elem.is_wml("ins"))
}

pub(super) fn elem_is_move_to(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::RevisionMoveTo
        || (elem.kind == NodeKind::Generic && elem.is_wml("moveTo"))
}

pub(super) fn elem_is_del(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::RevisionDelete || (elem.kind == NodeKind::Generic && elem.is_wml("del"))
}

pub(super) fn elem_is_move_from(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::RevisionMoveFrom
        || (elem.kind == NodeKind::Generic && elem.is_wml("moveFrom"))
}

pub(super) fn rev_author_visible(elem: &OoxmlElement, filter: &MarkupFilter) -> bool {
    let author = elem.wml_attr("author").unwrap_or("");
    filter.is_author_visible(author)
}

pub(super) fn rev_mark_for_elem(elem: &OoxmlElement, kind: RevisionKind) -> ActiveRevisionMark {
    ActiveRevisionMark {
        revision_id: elem.wml_attr("id").map(str::to_owned),
        author: elem.wml_attr("author").map(str::to_owned),
        kind,
    }
}

pub(super) fn find_visible_rpr_change<'a>(
    run: &'a OoxmlElement,
    filter: &MarkupFilter,
) -> Option<&'a OoxmlElement> {
    if !filter.show_formatting {
        return None;
    }
    let rpr = run
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.kind == NodeKind::RunProperties || c.is_wml("rPr"))?;
    rpr.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("rPrChange") && rev_author_visible(c, filter))
        .map(Arc::as_ref)
}

pub(super) fn direct_visible_revision_match(
    elem: &OoxmlElement,
    inside_props: bool,
    filter: &MarkupFilter,
) -> Option<bool> {
    if elem_is_del(elem) || elem_is_move_from(elem) {
        return Some(filter.show_insertions_deletions && rev_author_visible(elem, filter));
    }
    if elem_is_ins(elem) || elem_is_move_to(elem) {
        return (filter.show_insertions_deletions && rev_author_visible(elem, filter))
            .then_some(true);
    }
    if elem.namespace == XmlNamespace::Wml
        && (matches!(
            elem.local_name.as_ref(),
            "cellIns" | "cellDel" | "cellMerge"
        ) || is_custom_xml_range_start(elem))
    {
        return Some(filter.show_insertions_deletions && rev_author_visible(elem, filter));
    }
    if is_property_revision_element(elem)
        || (elem.namespace == XmlNamespace::Wml && elem.local_name.as_ref() == "numberingChange")
    {
        return Some(filter.show_formatting && rev_author_visible(elem, filter));
    }
    if (elem.kind == NodeKind::DeletedText
        || (elem.kind == NodeKind::Generic
            && elem.namespace == XmlNamespace::Wml
            && matches!(elem.local_name.as_ref(), "delText" | "delInstrText")))
        && filter.show_insertions_deletions
        && !inside_props
    {
        return Some(true);
    }
    None
}

pub(super) fn scan_visible_changes_in_tree(
    elem: &OoxmlElement,
    inside_props: bool,
    depth: usize,
    filter: &MarkupFilter,
) -> bool {
    if depth > MAX_INLINE_DEPTH || elem.is_wml("txbxContent") {
        return false;
    }
    if let Some(matched) = direct_visible_revision_match(elem, inside_props, filter) {
        return matched;
    }

    let next_in_props = inside_props || is_property_container(elem);
    elem.children.iter().any(|child| {
        child
            .as_element()
            .is_some_and(|e| scan_visible_changes_in_tree(e, next_in_props, depth + 1, filter))
    })
}

pub(super) fn emit_leaf_element(
    elem: &OoxmlElement,
    allow_del_text: bool,
    active_rev: Option<&ActiveRevisionMark>,
    state: &mut ProjectionState<'_>,
) -> bool {
    if elem.kind == NodeKind::Text || (allow_del_text && elem.kind == NodeKind::DeletedText) {
        for child in &elem.children {
            if let Some(t) = child.as_text() {
                state.push_text(&t.value, active_rev);
            }
        }
        return true;
    }
    if elem.kind == NodeKind::Generic {
        if elem.is_wml("t") || (allow_del_text && elem.is_wml("delText")) {
            for child in &elem.children {
                if let Some(t) = child.as_text() {
                    state.push_text(&t.value, active_rev);
                }
            }
            return true;
        }
        if elem.is_wml("noBreakHyphen") {
            state.push_char('\u{2011}', active_rev);
            return true;
        }
        if elem.is_wml("softHyphen") {
            state.push_char('\u{00AD}', active_rev);
            return true;
        }
        if elem.is_wml("sym") {
            state.push_char('(', active_rev);
            return true;
        }
        if elem.is_wml("ruby") {
            state.push_char('\u{FFFC}', active_rev);
            return true;
        }
        return false;
    }
    match elem.kind {
        NodeKind::Tab => {
            state.push_char('\t', active_rev);
            true
        }
        NodeKind::HardBreak => {
            let ch = if elem.local_name.as_ref() != "cr" && elem.wml_attr("type") == Some("page") {
                '\u{000C}'
            } else {
                '\n'
            };
            state.push_char(ch, active_rev);
            true
        }
        NodeKind::Drawing | NodeKind::EmbeddedObject | NodeKind::NoteReference | NodeKind::Ruby => {
            state.push_char('\u{FFFC}', active_rev);
            true
        }
        _ => false,
    }
}

pub(super) fn should_suppress_skipped_elem(elem: &OoxmlElement) -> bool {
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
    ) || is_custom_xml_range_marker(elem)
        || (elem.kind == NodeKind::Generic
            && elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "delInstrText" | "instrText" | "fldChar"
            ))
}

pub(super) fn project_inline_children(
    children: &[OoxmlNode],
    depth: usize,
    active_rev: Option<&ActiveRevisionMark>,
    allow_del_text: bool,
    state: &mut ProjectionState<'_>,
) {
    for child in children {
        if let Some(elem) = child.as_element() {
            project_inline_elem(elem, depth + 1, active_rev, allow_del_text, state);
        }
    }
}

pub(super) fn project_revision_wrapper(
    elem: &OoxmlElement,
    depth: usize,
    active_rev: Option<&ActiveRevisionMark>,
    allow_del_text: bool,
    state: &mut ProjectionState<'_>,
) {
    let is_ins_like = elem_is_ins(elem) || elem_is_move_to(elem);
    let kind = if elem_is_ins(elem) {
        RevisionKind::Insertion
    } else if elem_is_move_to(elem) {
        RevisionKind::MoveTo
    } else if elem_is_del(elem) {
        RevisionKind::Deletion
    } else {
        RevisionKind::MoveFrom
    };

    match state.mode {
        MarkupViewMode::NoMarkup | MarkupViewMode::SimpleMarkup => {
            if is_ins_like {
                project_inline_children(&elem.children, depth, None, false, state);
            } else {
                collect_comment_markers_only(elem, depth, state);
            }
        }
        MarkupViewMode::Original => {
            if is_ins_like {
                collect_comment_markers_only(elem, depth, state);
            } else {
                project_inline_children(&elem.children, depth, None, true, state);
            }
        }
        MarkupViewMode::AllMarkup => {
            let visible =
                state.filter.show_insertions_deletions && rev_author_visible(elem, state.filter);
            if is_ins_like {
                let mark = if visible {
                    state.has_changes = true;
                    Some(rev_mark_for_elem(elem, kind))
                } else {
                    None
                };
                let effective = mark.as_ref().or(active_rev);
                project_inline_children(&elem.children, depth, effective, allow_del_text, state);
            } else if visible {
                state.has_changes = true;
                let mark = rev_mark_for_elem(elem, kind);
                project_inline_children(&elem.children, depth, Some(&mark), true, state);
            } else {
                collect_comment_markers_only(elem, depth, state);
            }
        }
    }
}

pub(super) fn project_inline_elem(
    elem: &OoxmlElement,
    depth: usize,
    active_rev: Option<&ActiveRevisionMark>,
    allow_del_text: bool,
    state: &mut ProjectionState<'_>,
) {
    if depth > MAX_INLINE_DEPTH || elem.is_wml("txbxContent") {
        return;
    }
    state.handle_comment_marker(elem);

    if elem_is_ins(elem) || elem_is_move_to(elem) || elem_is_del(elem) || elem_is_move_from(elem) {
        project_revision_wrapper(elem, depth, active_rev, allow_del_text, state);
        return;
    }
    if should_suppress_skipped_elem(elem) {
        if state.mode == MarkupViewMode::AllMarkup
            && ((is_custom_xml_range_start(elem)
                && state.filter.show_insertions_deletions
                && rev_author_visible(elem, state.filter))
                || (elem.kind == NodeKind::Generic
                    && elem.is_wml("delInstrText")
                    && state.filter.show_insertions_deletions))
        {
            state.has_changes = true;
        }
        collect_comment_markers_only(elem, depth, state);
        return;
    }
    if elem.kind == NodeKind::DeletedText
        || (elem.kind == NodeKind::Generic && elem.is_wml("delText"))
    {
        if allow_del_text {
            let _ = emit_leaf_element(elem, true, active_rev, state);
        }
        return;
    }
    if emit_leaf_element(elem, allow_del_text, active_rev, state) {
        return;
    }

    if elem.kind == NodeKind::Run || (elem.kind == NodeKind::Generic && elem.is_wml("r")) {
        let fmt_mark = if state.mode == MarkupViewMode::AllMarkup {
            if let Some(chg) = find_visible_rpr_change(elem, state.filter) {
                state.has_changes = true;
                active_rev
                    .is_none()
                    .then(|| rev_mark_for_elem(chg, RevisionKind::FormatChange))
            } else {
                None
            }
        } else {
            None
        };
        let effective = fmt_mark.as_ref().or(active_rev);
        project_inline_children(&elem.children, depth, effective, allow_del_text, state);
        return;
    }

    if elem.kind == NodeKind::ContentControl {
        if let Some(content) = elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| {
                c.kind == NodeKind::ContentControlContent
                    || (c.kind == NodeKind::Generic && c.is_wml("sdtContent"))
            })
        {
            project_inline_children(&content.children, depth, active_rev, allow_del_text, state);
        }
        return;
    }

    if matches!(elem.kind, NodeKind::Hyperlink | NodeKind::FldSimple)
        || is_transparent_generic_inline(elem)
    {
        project_inline_children(&elem.children, depth, active_rev, allow_del_text, state);
    }
}

/// Projects `paragraph` text and revision/comment spans for `mode` and `filter`.
#[must_use]
pub fn project_paragraph_for_markup_mode(
    paragraph: &OoxmlElement,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
) -> MarkupParagraphProjection {
    let mut state = ProjectionState::new(mode, filter);
    for child in &paragraph.children {
        if let Some(elem) = child.as_element() {
            if mode == MarkupViewMode::AllMarkup
                && (elem.kind == NodeKind::ParagraphProperties || elem.is_wml("pPr"))
                && scan_visible_changes_in_tree(elem, true, 0, filter)
            {
                state.has_changes = true;
            }
            project_inline_elem(elem, 0, None, false, &mut state);
        }
    }
    let has_changes = match mode {
        MarkupViewMode::NoMarkup | MarkupViewMode::Original => false,
        MarkupViewMode::AllMarkup => state.has_changes,
        MarkupViewMode::SimpleMarkup => paragraph
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| scan_visible_changes_in_tree(e, false, 0, filter)),
    };
    MarkupParagraphProjection {
        text: state.text,
        spans: state.spans,
        has_changes,
    }
}

pub(super) fn find_tc_pr_child<'a>(
    tc_pr: Option<&'a OoxmlElement>,
    name: &str,
) -> Option<&'a OoxmlElement> {
    tc_pr?
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml(name))
        .map(Arc::as_ref)
}

pub(super) fn cell_author_owned(elem: &OoxmlElement) -> String {
    elem.wml_attr("author").unwrap_or("").to_owned()
}
