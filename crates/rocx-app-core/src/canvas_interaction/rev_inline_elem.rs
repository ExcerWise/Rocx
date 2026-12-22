use super::{
    BTreeMap, BlockBox, CommentThread, EditorSession, InlineSpacerBox, InlineSpacerKind,
    MAX_INLINE_WALK_DEPTH, MarkupFilter, MarkupViewMode, NodeId, NodeKind, OoxmlElement, OoxmlNode,
    PageLayout, ParagraphBox, PartId, RevSpan, RevWalkState, XmlNamespace, find_element_in_part,
};

pub(super) fn select_comment_span_range(
    session: &EditorSession,
    para_len: usize,
) -> (usize, usize) {
    let focus = session.selection().focus();
    let focus_off = focus.utf16_offset as usize;
    if session.selection().is_caret_collapsed() {
        return (focus_off, focus_off);
    }
    let anchor = session.selection().anchor();
    if anchor.part_id == focus.part_id && anchor.paragraph_id == focus.paragraph_id {
        let a = anchor.utf16_offset as usize;
        return (a.min(focus_off), a.max(focus_off));
    }
    let ordered = session.ordered_selection();
    if ordered.end.part_id == focus.part_id && ordered.end.paragraph_id == focus.paragraph_id {
        (0, focus_off)
    } else {
        (focus_off, para_len.max(focus_off))
    }
}

pub(super) fn pick_comment_at_range<'a>(
    spans: &[(String, usize, usize)],
    threads_by_id: &BTreeMap<&'a str, &'a CommentThread>,
    range: (usize, usize),
    preferred_id: Option<&str>,
) -> Option<&'a CommentThread> {
    let (lo, hi) = range;
    let mut best: Option<(&CommentThread, bool, usize)> = None;
    for (cid, s, e) in spans {
        let Some(&thread) = threads_by_id.get(cid.as_str()) else {
            continue;
        };
        let (matched, interior) = if lo == hi {
            if *s < *e {
                (*s <= lo && lo <= *e, *s < lo && lo < *e)
            } else {
                (lo.abs_diff(*s) <= 1, lo == *s)
            }
        } else if *s < *e {
            (*s < hi && lo < *e, true)
        } else {
            (lo <= *s && *s <= hi, true)
        };
        if !matched {
            continue;
        }
        let is_pref = preferred_id == Some(thread.root.id.as_str());
        if is_pref {
            return Some(thread);
        }
        let width = e.saturating_sub(*s);
        let replace = match best {
            None => true,
            Some((_, prev_interior, prev_width)) => {
                (interior && !prev_interior) || (interior == prev_interior && width < prev_width)
            }
        };
        if replace {
            best = Some((thread, interior, width));
        }
    }
    best.map(|(thread, _, _)| thread)
}

pub(super) fn active_revision_node_at_selection(
    session: &EditorSession,
) -> Option<(PartId, NodeId)> {
    let focus = session.selection().focus();
    let part = session.package().part(&focus.part_id)?;
    let filter = session.markup_filter();
    let (para, block_rev) =
        find_paragraph_and_block_revision(&part.root, focus.paragraph_id, filter, None, 0)?;

    let mut walk = RevWalkState::new(session.markup_mode(), filter);
    for child in &para.children {
        if let Some(elem) = child.as_element() {
            collect_rev_inline_elem(elem, 0, None, false, &mut walk);
        }
    }

    let focus_off = focus.utf16_offset as usize;
    let mut matched = revision_at_offset(&walk.spans, focus_off);
    if matched.is_none() && !session.selection().is_caret_collapsed() {
        let anchor = session.selection().anchor();
        if anchor.part_id == focus.part_id && anchor.paragraph_id == focus.paragraph_id {
            matched = revision_in_range(&walk.spans, anchor.utf16_offset as usize, focus_off);
        }
    }
    let rev_id = matched
        .or(block_rev)
        .or_else(|| paragraph_level_revision_node(para, filter, focus_off == walk.cursor));
    rev_id.map(|nid| (focus.part_id.clone(), nid))
}

pub(super) fn revision_at_offset(spans: &[RevSpan], offset: usize) -> Option<NodeId> {
    if let Some(span) = spans.iter().find(|s| s.start <= offset && offset < s.end) {
        return span.rev_node_id;
    }
    spans
        .iter()
        .rev()
        .find(|s| s.start <= offset && offset <= s.end)
        .and_then(|s| s.rev_node_id)
}

pub(super) fn revision_in_range(spans: &[RevSpan], a: usize, b: usize) -> Option<NodeId> {
    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
    spans
        .iter()
        .find(|s| s.start < hi && s.end > lo && s.rev_node_id.is_some())
        .and_then(|s| s.rev_node_id)
}

pub(super) fn rev_elem_author_visible(elem: &OoxmlElement, filter: &MarkupFilter) -> bool {
    filter.is_author_visible(elem.wml_attr("author").unwrap_or(""))
}

pub(super) fn is_wml_ins_or_move_to(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::RevisionInsert | NodeKind::RevisionMoveTo
    ) || (elem.kind == NodeKind::Generic && (elem.is_wml("ins") || elem.is_wml("moveTo")))
}

pub(super) fn is_wml_del_or_move_from(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::RevisionDelete | NodeKind::RevisionMoveFrom
    ) || (elem.kind == NodeKind::Generic && (elem.is_wml("del") || elem.is_wml("moveFrom")))
}

pub(super) fn row_revision_marker(tr: &OoxmlElement, filter: &MarkupFilter) -> Option<NodeId> {
    if !filter.show_insertions_deletions {
        return None;
    }
    let tr_pr = tr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("trPr"))?;
    tr_pr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| {
            (c.is_wml("del") || c.is_wml("ins"))
                && c.wml_attr("id").is_some_and(|v| !v.trim().is_empty())
                && rev_elem_author_visible(c, filter)
        })
        .map(|c| c.id)
}

pub(super) fn find_paragraph_and_block_revision<'a>(
    elem: &'a OoxmlElement,
    target_para: NodeId,
    filter: &MarkupFilter,
    block_rev: Option<NodeId>,
    depth: usize,
) -> Option<(&'a OoxmlElement, Option<NodeId>)> {
    if depth > 256 {
        return None;
    }
    if elem.id == target_para {
        return Some((elem, block_rev));
    }
    let mut next_rev = block_rev;
    if (is_wml_ins_or_move_to(elem) || is_wml_del_or_move_from(elem))
        && filter.show_insertions_deletions
        && rev_elem_author_visible(elem, filter)
    {
        next_rev = Some(elem.id);
    } else if elem.kind == NodeKind::TableRow || elem.is_wml("tr") {
        next_rev = row_revision_marker(elem, filter).or(next_rev);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(found) =
                find_paragraph_and_block_revision(ce, target_para, filter, next_rev, depth + 1)
        {
            return Some(found);
        }
    }
    None
}

pub(super) fn collect_rev_inline_children(
    children: &[OoxmlNode],
    depth: usize,
    active_rev: Option<NodeId>,
    allow_del: bool,
    walk: &mut RevWalkState<'_>,
) {
    for child in children {
        if let Some(elem) = child.as_element() {
            collect_rev_inline_elem(elem, depth + 1, active_rev, allow_del, walk);
        }
    }
}

pub(super) fn collect_rev_inline_elem(
    elem: &OoxmlElement,
    depth: usize,
    active_rev: Option<NodeId>,
    allow_del: bool,
    walk: &mut RevWalkState<'_>,
) {
    if depth > MAX_INLINE_WALK_DEPTH || elem.is_wml("txbxContent") || is_skipped_non_rev(elem) {
        return;
    }
    if is_wml_ins_or_move_to(elem) {
        if walk.mode == MarkupViewMode::Original {
            return;
        }
        let next_rev = if walk.filter.show_insertions_deletions
            && rev_elem_author_visible(elem, walk.filter)
        {
            Some(elem.id)
        } else {
            active_rev
        };
        collect_rev_inline_children(&elem.children, depth, next_rev, allow_del, walk);
        return;
    }
    if is_wml_del_or_move_from(elem) {
        let visible =
            walk.filter.show_insertions_deletions && rev_elem_author_visible(elem, walk.filter);
        let include = match walk.mode {
            MarkupViewMode::NoMarkup | MarkupViewMode::SimpleMarkup => false,
            MarkupViewMode::Original => true,
            MarkupViewMode::AllMarkup => visible,
        };
        if !include {
            return;
        }
        let next_rev = if visible { Some(elem.id) } else { active_rev };
        collect_rev_inline_children(&elem.children, depth, next_rev, true, walk);
        return;
    }
    if collect_rev_leaf(elem, allow_del, active_rev, walk) {
        return;
    }
    if elem.kind == NodeKind::Run || (elem.kind == NodeKind::Generic && elem.is_wml("r")) {
        let fmt_rev = find_visible_rpr_change_id(elem, walk.filter);
        let effective = fmt_rev.or(active_rev);
        collect_rev_inline_children(&elem.children, depth, effective, allow_del, walk);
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
            collect_rev_inline_children(&content.children, depth, active_rev, allow_del, walk);
        }
        return;
    }
    if matches!(elem.kind, NodeKind::Hyperlink | NodeKind::FldSimple)
        || is_transparent_generic_inline(elem)
    {
        collect_rev_inline_children(&elem.children, depth, active_rev, allow_del, walk);
    }
}

pub(super) fn is_skipped_non_rev(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::ParagraphProperties
            | NodeKind::RunProperties
            | NodeKind::InstrText
            | NodeKind::FldChar
            | NodeKind::BookmarkStart
            | NodeKind::BookmarkEnd
            | NodeKind::CommentReference
    ) || elem.kind.is_range_marker_kind()
        || (elem.kind == NodeKind::Generic
            && elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "delInstrText" | "instrText" | "fldChar"
            ))
}

pub(super) fn collect_rev_leaf(
    elem: &OoxmlElement,
    allow_del: bool,
    rev: Option<NodeId>,
    walk: &mut RevWalkState<'_>,
) -> bool {
    let is_text = elem.kind == NodeKind::Text
        || (allow_del && elem.kind == NodeKind::DeletedText)
        || (elem.kind == NodeKind::Generic
            && (elem.is_wml("t") || (allow_del && elem.is_wml("delText"))));
    if is_text {
        for child in &elem.children {
            if let Some(t) = child.as_text() {
                walk.push_span(t.value.encode_utf16().count(), rev);
            }
        }
        return true;
    }
    let is_unit = matches!(
        elem.kind,
        NodeKind::Tab
            | NodeKind::HardBreak
            | NodeKind::Drawing
            | NodeKind::EmbeddedObject
            | NodeKind::NoteReference
    ) || (elem.kind == NodeKind::Generic
        && (elem.is_wml("noBreakHyphen")
            || elem.is_wml("softHyphen")
            || elem.is_wml("sym")
            || elem.is_wml("object")));
    if is_unit {
        walk.push_span(1, rev);
        return true;
    }
    false
}

pub(super) fn find_visible_rpr_change_id(
    run: &OoxmlElement,
    filter: &MarkupFilter,
) -> Option<NodeId> {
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
        .find(|c| c.is_wml("rPrChange") && rev_elem_author_visible(c, filter))
        .map(|c| c.id)
}

pub(super) fn paragraph_level_revision_node(
    para: &OoxmlElement,
    filter: &MarkupFilter,
    at_end: bool,
) -> Option<NodeId> {
    let p_pr = para
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.kind == NodeKind::ParagraphProperties || c.is_wml("pPr"))?;
    if at_end && filter.show_insertions_deletions {
        let p_rpr = p_pr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.kind == NodeKind::RunProperties || c.is_wml("rPr"));
        if let Some(rpr) = p_rpr
            && let Some(mark) = rpr
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| {
                    (is_wml_ins_or_move_to(c) || is_wml_del_or_move_from(c))
                        && rev_elem_author_visible(c, filter)
                })
        {
            return Some(mark.id);
        }
    }
    if filter.show_formatting {
        return p_pr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.is_wml("pPrChange") && rev_elem_author_visible(c, filter))
            .map(|c| c.id);
    }
    None
}

pub(super) fn find_hyperlink_at_caret(session: &EditorSession) -> Option<NodeId> {
    let focus = session.selection().focus();
    let part = session.package().part(&focus.part_id)?;
    let para = find_element_in_part(part, focus.paragraph_id)?;
    find_hyperlink_in_element(para, focus.utf16_offset)
}

pub(super) fn find_hyperlink_in_element(para: &OoxmlElement, target_utf16: u32) -> Option<NodeId> {
    let mut cursor_u16 = 0u32;
    walk_hyperlink_children(&para.children, 0, target_utf16, &mut cursor_u16)
}

#[doc(hidden)]
#[must_use]
pub fn find_hyperlink_in_element_for_test(
    para: &OoxmlElement,
    target_utf16: u32,
) -> Option<NodeId> {
    find_hyperlink_in_element(para, target_utf16)
}

pub(super) fn is_skipped_in_final_text(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::ParagraphProperties
            | NodeKind::RunProperties
            | NodeKind::RevisionDelete
            | NodeKind::RevisionMoveFrom
            | NodeKind::DeletedText
            | NodeKind::InstrText
            | NodeKind::FldChar
            | NodeKind::BookmarkStart
            | NodeKind::BookmarkEnd
            | NodeKind::CommentReference
    ) || elem.kind.is_range_marker_kind()
        || (elem.kind == NodeKind::Generic
            && elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "del" | "moveFrom" | "delText" | "delInstrText" | "instrText" | "fldChar"
            ))
}

pub(super) fn is_transparent_generic_inline(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::Generic
        && elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "smartTag" | "dir" | "bdo" | "customXml"
        )
}

pub(super) fn walk_hyperlink_children(
    children: &[OoxmlNode],
    depth: usize,
    target_utf16: u32,
    cursor_u16: &mut u32,
) -> Option<NodeId> {
    for child in children {
        if let Some(elem) = child.as_element()
            && let Some(found) = walk_hyperlink_elem(elem, depth + 1, target_utf16, cursor_u16)
        {
            return Some(found);
        }
    }
    None
}

pub(super) fn walk_hyperlink_elem(
    elem: &OoxmlElement,
    depth: usize,
    target_utf16: u32,
    cursor_u16: &mut u32,
) -> Option<NodeId> {
    if depth > MAX_INLINE_WALK_DEPTH || is_skipped_in_final_text(elem) {
        return None;
    }
    if elem.kind == NodeKind::Hyperlink
        || (elem.kind == NodeKind::Generic && elem.is_wml("hyperlink"))
    {
        let start = *cursor_u16;
        if let Some(nested) =
            walk_hyperlink_children(&elem.children, depth, target_utf16, cursor_u16)
        {
            return Some(nested);
        }
        if target_utf16 >= start && target_utf16 <= *cursor_u16 {
            return Some(elem.id);
        }
        return None;
    }
    match elem.kind {
        NodeKind::Text => {
            for child in &elem.children {
                if let Some(t) = child.as_text() {
                    let len16 = u32::try_from(t.value.encode_utf16().count()).unwrap_or(u32::MAX);
                    *cursor_u16 = cursor_u16.saturating_add(len16);
                }
            }
            None
        }
        NodeKind::Tab
        | NodeKind::HardBreak
        | NodeKind::Drawing
        | NodeKind::NoteReference
        | NodeKind::EmbeddedObject => {
            *cursor_u16 = cursor_u16.saturating_add(1);
            None
        }
        NodeKind::ContentControl => {
            let content = elem
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| {
                    c.kind == NodeKind::ContentControlContent
                        || (c.kind == NodeKind::Generic && c.is_wml("sdtContent"))
                })?;
            walk_hyperlink_children(&content.children, depth, target_utf16, cursor_u16)
        }
        NodeKind::Run
        | NodeKind::RevisionInsert
        | NodeKind::RevisionMoveTo
        | NodeKind::FldSimple => {
            walk_hyperlink_children(&elem.children, depth, target_utf16, cursor_u16)
        }
        NodeKind::Generic => walk_generic_hyperlink_elem(elem, depth, target_utf16, cursor_u16),
        _ => None,
    }
}

pub(super) fn walk_generic_hyperlink_elem(
    elem: &OoxmlElement,
    depth: usize,
    target_utf16: u32,
    cursor_u16: &mut u32,
) -> Option<NodeId> {
    if elem.is_wml("noBreakHyphen")
        || elem.is_wml("softHyphen")
        || elem.is_wml("sym")
        || elem.is_wml("object")
    {
        *cursor_u16 = cursor_u16.saturating_add(1);
        return None;
    }
    if elem.is_wml("r")
        || elem.is_wml("ins")
        || elem.is_wml("moveTo")
        || is_transparent_generic_inline(elem)
    {
        return walk_hyperlink_children(&elem.children, depth, target_utf16, cursor_u16);
    }
    None
}

pub(super) fn word_span_utf16_at(text: &str, utf16_offset: u32) -> Option<(u32, u32)> {
    let mut tokens: Vec<(u32, u32, bool)> = Vec::new();
    let mut u16_acc = 0u32;
    for ch in text.chars() {
        let len = ch.len_utf16() as u32;
        let is_word = ch.is_alphanumeric() || ch == '_';
        tokens.push((u16_acc, u16_acc.saturating_add(len), is_word));
        u16_acc = u16_acc.saturating_add(len);
    }
    if tokens.is_empty() {
        return None;
    }
    let target_idx = tokens
        .iter()
        .position(|(s, e, _)| utf16_offset >= *s && utf16_offset < *e)
        .or_else(|| {
            if utf16_offset > 0 {
                tokens
                    .iter()
                    .position(|(s, e, _)| utf16_offset > *s && utf16_offset <= *e)
            } else {
                Some(0)
            }
        })?;
    if !tokens[target_idx].2 {
        return None;
    }
    let mut lo = target_idx;
    while lo > 0 && tokens[lo - 1].2 {
        lo -= 1;
    }
    let mut hi = target_idx;
    while hi + 1 < tokens.len() && tokens[hi + 1].2 {
        hi += 1;
    }
    Some((tokens[lo].0, tokens[hi].1))
}

pub(super) fn slice_utf16_str(text: &str, start: usize, end: usize) -> Option<String> {
    let units: Vec<u16> = text.encode_utf16().collect();
    if start >= end || end > units.len() {
        return None;
    }
    String::from_utf16(&units[start..end]).ok()
}

pub(super) fn hyperlink_in_blocks(blocks: &[BlockBox], page_pt: (f64, f64)) -> Option<String> {
    for block in blocks {
        match block {
            BlockBox::Paragraph(para) => {
                if let Some(target) = hyperlink_in_paragraph(para, page_pt) {
                    return Some(target);
                }
            }
            BlockBox::Table(table) => {
                for row in table.rows.iter() {
                    for cell in row.cells.iter() {
                        if let Some(target) = hyperlink_in_blocks(&cell.blocks, page_pt) {
                            return Some(target);
                        }
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
    None
}

pub(super) fn hyperlink_in_paragraph(para: &ParagraphBox, page_pt: (f64, f64)) -> Option<String> {
    for line in para.lines.iter() {
        if page_pt.1 < line.rect.y0 || page_pt.1 > line.rect.y1 {
            continue;
        }
        for run in line.runs.iter() {
            if page_pt.0 >= run.x_pt
                && page_pt.0 <= run.x_pt + run.width_pt
                && let Some(target) = &run.hyperlink_target
            {
                return Some(target.as_ref().to_owned());
            }
        }
    }
    None
}

pub(super) fn find_inline_drawing_at_pt_in_page(
    page: &PageLayout,
    pt: kurbo::Point,
) -> Option<(NodeId, PartId, kurbo::Rect)> {
    find_inline_spacer_in_page(page, &|sp| {
        let rect = kurbo::Rect::new(
            sp.x_pt,
            sp.y_pt,
            sp.x_pt + sp.width_pt,
            sp.y_pt + sp.height_pt,
        );
        if !rect.contains(pt) {
            return None;
        }
        match &sp.kind {
            InlineSpacerKind::InlineDrawing(Some(d)) => {
                if super::is_non_zero_rotation(d.rotation_deg) {
                    let (lx, ly) = super::rotate_point_around(
                        (pt.x, pt.y),
                        d.rect.center(),
                        -d.rotation_deg,
                    );
                    if !d.rect.contains(kurbo::Point::new(lx, ly)) {
                        return None;
                    }
                }
                Some((d.node_id, d.part_id.clone(), rect))
            }
            InlineSpacerKind::AttachmentCard(card) => {
                Some((card.node_id, card.part_id.clone(), rect))
            }
            _ => None,
        }
    })
}

/// Walks all laid-out inline spacers on `page` across columns, nested tables, headers, footers,
/// footnotes, and endnotes until `matcher` returns `Some`.
#[must_use]
pub fn find_inline_spacer_in_page<T>(
    page: &PageLayout,
    matcher: &dyn Fn(&InlineSpacerBox) -> Option<T>,
) -> Option<T> {
    for col in page.columns.iter() {
        if let Some(found) = find_inline_spacer_in_blocks(&col.blocks, matcher) {
            return Some(found);
        }
    }
    for hf in page.headers.iter().chain(page.footers.iter()) {
        if let Some(found) = find_inline_spacer_in_blocks(&hf.blocks, matcher) {
            return Some(found);
        }
    }
    find_inline_spacer_in_blocks(&page.footnotes, matcher)
        .or_else(|| find_inline_spacer_in_blocks(&page.endnotes, matcher))
}

pub(super) fn find_inline_spacer_in_blocks<T>(
    blocks: &[BlockBox],
    matcher: &dyn Fn(&InlineSpacerBox) -> Option<T>,
) -> Option<T> {
    for block in blocks {
        match block {
            BlockBox::Paragraph(para) => {
                for line in para.lines.iter() {
                    for sp in line.spacers.iter() {
                        if let Some(found) = matcher(sp) {
                            return Some(found);
                        }
                    }
                }
            }
            BlockBox::Table(table) => {
                for row in table.rows.iter() {
                    for cell in row.cells.iter() {
                        if let Some(found) = find_inline_spacer_in_blocks(&cell.blocks, matcher) {
                            return Some(found);
                        }
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
    None
}
