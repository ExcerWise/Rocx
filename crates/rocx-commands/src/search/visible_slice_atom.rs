use super::{
    BTreeSet, BlockBox, CaretPosition, CountTotals, CursorSplitCtx, CursorSplitResult,
    EditorSession, MAX_INLINE_DEPTH, MAX_WALK_DEPTH, NodeId, NodeKind, NoteKind, OoxmlElement,
    OoxmlNode, OoxmlPart, ParagraphOffsetMap, SelectionCountResult, WordCountMethod, XmlNamespace,
    collect_visible_para_text, count_elem_tree, count_words_in_text, find_element_in_part,
    is_skipped_visible_elem, is_word_count_skipped_container, resolve_notes_part_for_count,
    run_has_vanish, selected_paragraphs,
};

pub(super) fn is_countable_note_element(elem: &OoxmlElement, expected_tag: &str) -> bool {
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

pub(super) fn count_notes_part(
    part: &OoxmlPart,
    expected_tag: &str,
    method: WordCountMethod,
    scratch: &mut String,
    totals: &mut CountTotals,
) {
    for child in &part.root.children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        if is_countable_note_element(elem, expected_tag) {
            count_elem_tree(elem, 0, method, scratch, totals);
        }
    }
}

pub(super) fn count_block_lines(blocks: &[BlockBox]) -> usize {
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

pub(super) fn split_in_notes_story(
    session: &EditorSession,
    note_kind: NoteKind,
    focus: &CaretPosition,
    method: WordCountMethod,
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
    let mut ctx = CursorSplitCtx::new(part, focus, session, method);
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

pub(super) fn walk_cursor_split_elem(
    elem: &OoxmlElement,
    depth: usize,
    ctx: &mut CursorSplitCtx<'_>,
) {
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
            accumulate_visible_text_stats(&ctx.scratch, ctx.method, target);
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

pub(super) fn split_paragraph_at_cursor(ctx: &mut CursorSplitCtx<'_>, para: &OoxmlElement) {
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
    accumulate_visible_text_stats(&ctx.scratch, ctx.method, &mut ctx.before);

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
    accumulate_visible_text_stats(&ctx.scratch, ctx.method, &mut ctx.after);
}

pub(super) fn accumulate_visible_text_stats(
    visible: &str,
    method: WordCountMethod,
    totals: &mut CountTotals,
) {
    totals.words = totals
        .words
        .saturating_add(count_words_in_text(visible, method));
    for ch in visible.chars() {
        if !matches!(ch, '\n' | '\u{000C}' | '\u{FFFC}') {
            totals.chars_with_spaces = totals.chars_with_spaces.saturating_add(1);
        }
        if !ch.is_whitespace() && ch != '\u{FFFC}' {
            totals.chars_no_spaces = totals.chars_no_spaces.saturating_add(1);
        }
    }
}

pub(super) fn compute_selection_counts(
    session: &EditorSession,
    method: WordCountMethod,
    scratch: &mut String,
) -> SelectionCountResult {
    let sel = session.selection();
    let story = sel.story();
    let Some(story_store) = session.store().open_story(story) else {
        return SelectionCountResult::default();
    };
    let Some(part) = session.package().part(story_store.target_part_id()) else {
        return SelectionCountResult::default();
    };

    if !sel.table_cells().is_empty() {
        return count_selected_table_cells(part, sel.table_cells(), method, scratch);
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
        accumulate_visible_text_stats(scratch, method, &mut totals);
    }

    SelectionCountResult {
        totals,
        has_selection: totals.paragraphs > 0,
    }
}

pub(super) fn count_selected_table_cells(
    part: &OoxmlPart,
    cells: &[NodeId],
    method: WordCountMethod,
    scratch: &mut String,
) -> SelectionCountResult {
    let mut seen_paras = BTreeSet::new();
    let mut totals = CountTotals::default();
    for &cid in cells {
        if let Some(cell) = find_element_in_part(part, cid) {
            count_cell_paragraphs(cell, 0, method, &mut seen_paras, scratch, &mut totals);
        }
    }
    SelectionCountResult {
        totals,
        has_selection: !cells.is_empty(),
    }
}

pub(super) fn count_cell_paragraphs(
    elem: &OoxmlElement,
    depth: usize,
    method: WordCountMethod,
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
            accumulate_visible_text_stats(scratch, method, totals);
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
            count_cell_paragraphs(ce, depth + 1, method, seen, scratch, totals);
        }
    }
}

pub(super) fn collect_visible_slice(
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

pub(super) fn collect_visible_slice_nodes(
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

pub(super) fn collect_visible_slice_atom_or_container(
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

pub(super) fn unit_atom_for_word_count(elem: &OoxmlElement) -> Option<char> {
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
