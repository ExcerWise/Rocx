use super::{
    Arc, InlineAtomInsert, MAX_INLINE_DEPTH, NodeId, NodeIdAllocator, NodeKind, OoxmlElement,
    OoxmlNode, OoxmlPackage, OoxmlPart, PartIndex, StoreRejection, WmlBuilder, XmlNamespace,
    ancestor_data_bound_sdt_resolvable, ancestor_sdt_lock, find_element_indexed, is_ppr,
    is_valid_xml_text, paragraph_touches_revision_span, sdt_binding_is_resolvable,
    sdt_own_lock_state,
};

/// Converts a UTF-16 offset into a UTF-8 byte index inside `s`, rejecting surrogate splits.
pub fn utf16_offset_to_byte_offset(s: &str, utf16_offset: usize) -> Result<usize, StoreRejection> {
    if utf16_offset == 0 {
        return Ok(0);
    }
    let mut acc = 0usize;
    for (byte_idx, ch) in s.char_indices() {
        if acc == utf16_offset {
            return Ok(byte_idx);
        }
        let units = ch.len_utf16();
        if acc + units > utf16_offset {
            return Err(StoreRejection::SplitsSurrogatePair);
        }
        acc += units;
    }
    if acc == utf16_offset {
        Ok(s.len())
    } else {
        Err(StoreRejection::OutOfBounds)
    }
}

pub(crate) fn is_skipped_inline(elem: &OoxmlElement) -> bool {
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

pub(super) fn is_one_unit_generic(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::Generic
        && elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "noBreakHyphen" | "softHyphen" | "sym"
        )
}

pub(crate) fn is_run_like(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::Run || (elem.kind == NodeKind::Generic && elem.is_wml("r"))
}

pub(crate) fn is_transparent_inline_wrapper(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::Generic
        && elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "smartTag" | "dir" | "bdo" | "customXml"
        )
}

pub(crate) fn sdt_content_index(sdt: &OoxmlElement) -> Option<usize> {
    sdt.children.iter().position(|c| {
        c.as_element().is_some_and(|e| {
            e.kind == NodeKind::ContentControlContent
                || (e.kind == NodeKind::Generic && e.is_wml("sdtContent"))
        })
    })
}

pub(crate) fn validate_inline_plain_text(label: &str, text: &str) -> Result<(), StoreRejection> {
    if !is_valid_xml_text(text) || text.contains(['\n', '\r']) {
        return Err(StoreRejection::InvalidArgs(format!(
            "{label} must be valid XML 1.0 text without raw CR/LF line breaks"
        )));
    }
    Ok(())
}

pub(super) fn is_transparent_generic(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::Generic
        && elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "r" | "ins" | "moveTo" | "smartTag" | "dir" | "bdo" | "customXml"
        )
}

pub(super) fn is_unit_atom(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::Tab
            | NodeKind::HardBreak
            | NodeKind::Drawing
            | NodeKind::EmbeddedObject
            | NodeKind::NoteReference
            | NodeKind::Ruby
    ) || is_one_unit_generic(elem)
}

/// Returns `true` when `elem` occupies exactly one UTF-16 code unit in inline store/command indexing.
#[must_use]
pub fn is_inline_unit_atom(elem: &OoxmlElement) -> bool {
    is_unit_atom(elem)
}

pub(crate) fn elem_utf16_len(elem: &OoxmlElement) -> usize {
    fn walk(elem: &OoxmlElement, depth: usize) -> usize {
        if depth > MAX_INLINE_DEPTH || is_skipped_inline(elem) {
            return 0;
        }
        match elem.kind {
            NodeKind::Text => elem
                .children
                .iter()
                .filter_map(OoxmlNode::as_text)
                .map(|t| t.value.encode_utf16().count())
                .sum(),
            _ if is_unit_atom(elem) => 1,
            NodeKind::ContentControl => elem
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| {
                    c.kind == NodeKind::ContentControlContent
                        || (c.kind == NodeKind::Generic && c.is_wml("sdtContent"))
                })
                .map_or(0, |c| {
                    c.children
                        .iter()
                        .filter_map(OoxmlNode::as_element)
                        .map(|inner| walk(inner, depth + 1))
                        .sum()
                }),
            NodeKind::Run
            | NodeKind::RevisionInsert
            | NodeKind::RevisionMoveTo
            | NodeKind::Hyperlink
            | NodeKind::FldSimple => elem
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .map(|ce| walk(ce, depth + 1))
                .sum(),
            NodeKind::Generic if is_transparent_generic(elem) => elem
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .map(|ce| walk(ce, depth + 1))
                .sum(),
            _ => 0,
        }
    }
    walk(elem, 0)
}

/// Computes the Final projected UTF-16 length of `paragraph`.
#[must_use]
pub fn paragraph_utf16_len(paragraph: &OoxmlElement) -> usize {
    paragraph
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .map(|e| elem_utf16_len(e))
        .sum()
}

pub(super) fn concat_text_children(elem: &OoxmlElement) -> String {
    let mut out = String::new();
    for child in &elem.children {
        if let Some(t) = child.as_text() {
            out.push_str(&t.value);
        }
    }
    out
}

pub(crate) fn check_offset_surrogate(
    paragraph: &OoxmlElement,
    target_offset: usize,
) -> Result<(), StoreRejection> {
    fn walk(
        elem: &OoxmlElement,
        target: usize,
        cursor: &mut usize,
        depth: usize,
    ) -> Result<(), StoreRejection> {
        if depth > MAX_INLINE_DEPTH || is_skipped_inline(elem) {
            return Ok(());
        }
        if elem.kind == NodeKind::Text {
            let text = concat_text_children(elem);
            let len = text.encode_utf16().count();
            if target > *cursor && target < *cursor + len {
                let _ = utf16_offset_to_byte_offset(&text, target - *cursor)?;
            }
            *cursor += len;
            return Ok(());
        }
        if is_unit_atom(elem) {
            *cursor += 1;
            return Ok(());
        }
        if elem.kind == NodeKind::ContentControl {
            if let Some(content) =
                elem.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|c| {
                        c.kind == NodeKind::ContentControlContent
                            || (c.kind == NodeKind::Generic && c.is_wml("sdtContent"))
                    })
            {
                for child in &content.children {
                    if let Some(ce) = child.as_element() {
                        walk(ce, target, cursor, depth + 1)?;
                    }
                }
            }
            return Ok(());
        }
        if matches!(
            elem.kind,
            NodeKind::Run
                | NodeKind::RevisionInsert
                | NodeKind::RevisionMoveTo
                | NodeKind::Hyperlink
                | NodeKind::FldSimple
        ) || is_transparent_generic(elem)
        {
            for child in &elem.children {
                if let Some(ce) = child.as_element() {
                    walk(ce, target, cursor, depth + 1)?;
                }
            }
        }
        Ok(())
    }

    let mut cursor = 0usize;
    for child in &paragraph.children {
        if let Some(ce) = child.as_element() {
            walk(ce, target_offset, &mut cursor, 0)?;
        }
    }
    Ok(())
}

pub(super) fn is_inline_sdt_locked_for_ctx(
    ctx: Option<(&OoxmlPackage, &OoxmlPart, &PartIndex)>,
    sdt: &OoxmlElement,
) -> bool {
    let lock = sdt_own_lock_state(sdt);
    if lock.content_locked || lock.wrapper_locked {
        return true;
    }
    lock.data_bound
        && !ctx
            .is_some_and(|(pkg, part, index)| sdt_binding_is_resolvable(pkg, part, index, sdt.id))
}

pub(super) fn touches_inline_span(
    q_start: usize,
    q_end: usize,
    s_start: usize,
    s_end: usize,
) -> bool {
    if q_start == q_end {
        s_start <= q_start && q_start <= s_end
    } else {
        q_start < s_end && q_end > s_start
    }
}

pub(super) fn walk_inline_lock_check(
    ctx: Option<(&OoxmlPackage, &OoxmlPart, &PartIndex)>,
    elem: &OoxmlElement,
    range: (usize, usize),
    cursor: &mut usize,
    depth: usize,
) -> Result<(), StoreRejection> {
    if depth > MAX_INLINE_DEPTH || is_skipped_inline(elem) {
        return Ok(());
    }
    let (q_start, q_end) = range;
    if elem.kind == NodeKind::ContentControl || elem.is_wml("sdt") {
        let span_start = *cursor;
        let span_end = span_start + elem_utf16_len(elem);
        if touches_inline_span(q_start, q_end, span_start, span_end) {
            if is_inline_sdt_locked_for_ctx(ctx, elem) {
                return Err(StoreRejection::ContentControlLocked);
            }
            if let Some(idx) = sdt_content_index(elem)
                && let Some(content) = elem.children[idx].as_element()
            {
                let mut inner_cursor = span_start;
                for inner in content.children.iter().filter_map(OoxmlNode::as_element) {
                    walk_inline_lock_check(ctx, inner, range, &mut inner_cursor, depth + 1)?;
                }
            }
        }
        *cursor = span_end;
        return Ok(());
    }
    let is_wrapper = matches!(
        elem.kind,
        NodeKind::Hyperlink
            | NodeKind::FldSimple
            | NodeKind::RevisionInsert
            | NodeKind::RevisionMoveTo
    ) || is_transparent_inline_wrapper(elem)
        || (elem.kind == NodeKind::Generic
            && elem.namespace == XmlNamespace::Wml
            && matches!(elem.local_name.as_ref(), "ins" | "moveTo"));
    if is_wrapper {
        for ce in elem.children.iter().filter_map(OoxmlNode::as_element) {
            walk_inline_lock_check(ctx, ce, range, cursor, depth + 1)?;
        }
        return Ok(());
    }
    *cursor += elem_utf16_len(elem);
    Ok(())
}

pub(super) fn check_inline_range_not_locked_ctx(
    ctx: Option<(&OoxmlPackage, &OoxmlPart, &PartIndex)>,
    paragraph: &OoxmlElement,
    start: usize,
    end: usize,
) -> Result<(), StoreRejection> {
    let mut cursor = 0usize;
    for ce in paragraph.children.iter().filter_map(OoxmlNode::as_element) {
        if !is_ppr(ce) {
            walk_inline_lock_check(ctx, ce, (start, end), &mut cursor, 0)?;
        }
    }
    Ok(())
}

pub(crate) fn check_inline_range_not_locked(
    paragraph: &OoxmlElement,
    start: usize,
    end: usize,
) -> Result<(), StoreRejection> {
    check_inline_range_not_locked_ctx(None, paragraph, start, end)
}

pub(crate) fn require_paragraph_editable<'a>(
    part: &'a OoxmlPart,
    index: &PartIndex,
    paragraph_id: NodeId,
    start: usize,
    end: usize,
    check_content_lock: bool,
) -> Result<&'a Arc<OoxmlElement>, StoreRejection> {
    require_paragraph_editable_with_revisions(
        part,
        index,
        paragraph_id,
        start,
        end,
        check_content_lock,
        true,
    )
}

pub(crate) fn require_paragraph_editable_with_revisions<'a>(
    part: &'a OoxmlPart,
    index: &PartIndex,
    paragraph_id: NodeId,
    start: usize,
    end: usize,
    check_content_lock: bool,
    reject_revision_spans: bool,
) -> Result<&'a Arc<OoxmlElement>, StoreRejection> {
    let para =
        find_element_indexed(part, index, paragraph_id).ok_or(StoreRejection::NodeNotFound)?;
    if para.kind != NodeKind::Paragraph {
        return Err(StoreRejection::InvalidOperation(
            "target node is not a paragraph".to_owned(),
        ));
    }
    let len = paragraph_utf16_len(para);
    if start > len || end > len {
        return Err(StoreRejection::OutOfBounds);
    }
    check_offset_surrogate(para, start)?;
    if end != start {
        check_offset_surrogate(para, end)?;
    }
    if reject_revision_spans && paragraph_touches_revision_span(para, start, end) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    if check_content_lock {
        let lock = ancestor_sdt_lock(part, index, paragraph_id);
        if lock.content_locked || lock.data_bound {
            return Err(StoreRejection::ContentControlLocked);
        }
        check_inline_range_not_locked(para, start, end)?;
    }
    Ok(para)
}

pub(super) fn require_paragraph_editable_in_pkg<'a>(
    pkg: &OoxmlPackage,
    part: &'a OoxmlPart,
    index: &PartIndex,
    paragraph_id: NodeId,
    start: usize,
    end: usize,
) -> Result<&'a Arc<OoxmlElement>, StoreRejection> {
    let para = require_paragraph_editable(part, index, paragraph_id, start, end, false)?;
    let lock = ancestor_sdt_lock(part, index, paragraph_id);
    if lock.content_locked {
        return Err(StoreRejection::ContentControlLocked);
    }
    if lock.data_bound && !ancestor_data_bound_sdt_resolvable(pkg, part, index, paragraph_id) {
        return Err(StoreRejection::ContentControlLocked);
    }
    check_inline_range_not_locked_ctx(Some((pkg, part, index)), para, start, end)?;
    Ok(para)
}

pub(super) fn insert_atom_into_run(
    run: &Arc<OoxmlElement>,
    local_offset: usize,
    atom: &InlineAtomInsert<'_>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    let mut cursor = 0usize;
    let mut inserted = false;
    let mut out_children = Vec::with_capacity(run.children.len() + 2);

    for child in &run.children {
        let Some(ce) = child.as_element() else {
            out_children.push(child.clone());
            continue;
        };
        if inserted || is_skipped_inline(ce) {
            out_children.push(child.clone());
            continue;
        }
        if ce.kind == NodeKind::Text {
            let full = concat_text_children(ce);
            let len = full.encode_utf16().count();
            if local_offset >= cursor && local_offset <= cursor + len {
                let rel_byte = utf16_offset_to_byte_offset(&full, local_offset - cursor)?;
                match atom {
                    InlineAtomInsert::Text(s) => {
                        let mut merged = String::with_capacity(full.len() + s.len());
                        merged.push_str(&full[..rel_byte]);
                        merged.push_str(s);
                        merged.push_str(&full[rel_byte..]);
                        out_children.push(OoxmlNode::Element(builder.text_elem(alloc, &merged)));
                    }
                    InlineAtomInsert::Tab
                    | InlineAtomInsert::HardBreak
                    | InlineAtomInsert::PageBreak => {
                        let left = &full[..rel_byte];
                        let right = &full[rel_byte..];
                        if !left.is_empty() {
                            out_children.push(OoxmlNode::Element(builder.text_elem(alloc, left)));
                        }
                        out_children
                            .push(OoxmlNode::Element(atom.build_run_children(builder, alloc)));
                        if !right.is_empty() {
                            out_children.push(OoxmlNode::Element(builder.text_elem(alloc, right)));
                        }
                    }
                }
                inserted = true;
            } else {
                out_children.push(child.clone());
            }
            cursor += len;
        } else {
            let len = elem_utf16_len(ce);
            if local_offset == cursor {
                out_children.push(OoxmlNode::Element(atom.build_run_children(builder, alloc)));
                out_children.push(child.clone());
                inserted = true;
            } else if local_offset == cursor + len {
                out_children.push(child.clone());
                out_children.push(OoxmlNode::Element(atom.build_run_children(builder, alloc)));
                inserted = true;
            } else {
                out_children.push(child.clone());
            }
            cursor += len;
        }
    }

    if !inserted {
        out_children.push(OoxmlNode::Element(atom.build_run_children(builder, alloc)));
    }
    Ok(run.with_children(out_children))
}

pub(super) fn run_has_non_text_markup(run: &OoxmlElement) -> bool {
    run.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|c| {
            matches!(
                c.kind,
                NodeKind::FldChar
                    | NodeKind::InstrText
                    | NodeKind::DeletedText
                    | NodeKind::CommentReference
                    | NodeKind::NoteReference
                    | NodeKind::NoteRef
                    | NodeKind::Separator
                    | NodeKind::ContinuationSeparator
                    | NodeKind::Drawing
                    | NodeKind::EmbeddedObject
                    | NodeKind::Ruby
            ) || (c.kind == NodeKind::Generic
                && c.namespace == XmlNamespace::Wml
                && matches!(
                    c.local_name.as_ref(),
                    "fldChar" | "instrText" | "delText" | "delInstrText"
                ))
        })
}

pub(super) fn is_editable_text_run(run: &OoxmlElement) -> bool {
    is_run_like(run)
        && !run_has_non_text_markup(run)
        && (elem_utf16_len(run) > 0
            || run
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|c| c.kind == NodeKind::Text))
}

pub(crate) fn update_field_depth_for_run(run: &OoxmlElement, depth: &mut usize) {
    for child in &run.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.kind == NodeKind::FldChar || (ce.kind == NodeKind::Generic && ce.is_wml("fldChar")) {
            match ce.wml_attr("fldCharType") {
                Some("begin") => *depth = depth.saturating_add(1),
                Some("end") => *depth = depth.saturating_sub(1),
                _ => {}
            }
        }
    }
}

pub(super) fn insert_atom_into_children_inner(
    children: &[OoxmlNode],
    offset: usize,
    atom: &InlineAtomInsert<'_>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    depth: usize,
) -> Result<(Vec<OoxmlNode>, bool), StoreRejection> {
    if depth > MAX_INLINE_DEPTH {
        return Ok((children.to_vec(), false));
    }
    let mut cursor = 0usize;
    let mut out = Vec::with_capacity(children.len() + 1);
    let mut inserted = false;
    let mut field_depth = 0usize;
    let mut fallback_idx: Option<usize> = if offset == 0 {
        let after_ppr = children
            .iter()
            .position(|n| n.as_element().is_none_or(|e| !is_ppr(e)))
            .unwrap_or(children.len());
        Some(after_ppr)
    } else {
        None
    };

    for child in children {
        let Some(ce) = child.as_element() else {
            out.push(child.clone());
            continue;
        };
        if inserted {
            out.push(child.clone());
            continue;
        }
        if is_ppr(ce) {
            out.push(child.clone());
            if offset == 0 && fallback_idx.is_none_or(|i| i < out.len()) {
                fallback_idx = Some(out.len());
            }
            continue;
        }

        if is_run_like(ce) {
            let len = elem_utf16_len(ce);
            let c_start = cursor;
            let c_end = cursor + len;
            let editable = is_editable_text_run(ce);
            let accepts = if field_depth == 0 {
                editable && offset >= c_start && offset <= c_end
            } else {
                editable && offset > c_start && offset < c_end
            };

            if accepts {
                let updated_run = insert_atom_into_run(ce, offset - c_start, atom, builder, alloc)?;
                out.push(OoxmlNode::Element(updated_run));
                inserted = true;
            } else {
                update_field_depth_for_run(ce, &mut field_depth);
                out.push(child.clone());
                if c_end == offset && field_depth == 0 {
                    fallback_idx = Some(out.len());
                }
            }
            cursor = c_end;
            continue;
        }

        if is_skipped_inline(ce) {
            out.push(child.clone());
            continue;
        }

        let len = elem_utf16_len(ce);
        let c_start = cursor;
        let c_end = cursor + len;

        if (ce.kind == NodeKind::Hyperlink || ce.kind == NodeKind::FldSimple)
            && offset > c_start
            && offset < c_end
        {
            let (nested, did_insert) = insert_atom_into_children_inner(
                &ce.children,
                offset - c_start,
                atom,
                builder,
                alloc,
                depth + 1,
            )?;
            out.push(OoxmlNode::Element(ce.with_children(nested)));
            inserted = did_insert;
        } else if (ce.kind == NodeKind::ContentControl || ce.is_wml("sdt"))
            && offset >= c_start
            && offset <= c_end
            && field_depth == 0
            && let Some(content_idx) = sdt_content_index(ce)
            && let Some(content) = ce.children[content_idx].as_element()
        {
            let (nested, did_insert) = insert_atom_into_children_inner(
                &content.children,
                offset - c_start,
                atom,
                builder,
                alloc,
                depth + 1,
            )?;
            let mut next_sdt_children = ce.children.to_vec();
            next_sdt_children[content_idx] = OoxmlNode::Element(content.with_children(nested));
            out.push(OoxmlNode::Element(ce.with_children(next_sdt_children)));
            inserted = did_insert;
        } else if is_transparent_inline_wrapper(ce) && offset >= c_start && offset <= c_end {
            let (nested, did_insert) = insert_atom_into_children_inner(
                &ce.children,
                offset - c_start,
                atom,
                builder,
                alloc,
                depth + 1,
            )?;
            out.push(OoxmlNode::Element(ce.with_children(nested)));
            inserted = did_insert;
        } else {
            out.push(child.clone());
        }
        cursor = c_end;
        if !inserted && cursor == offset && field_depth == 0 {
            fallback_idx = Some(out.len());
        }
    }

    if !inserted && (depth == 0 || offset <= cursor) {
        let new_child = atom.build_run_children(builder, alloc);
        let new_run = builder.elem(
            alloc.alloc(),
            NodeKind::Run,
            "r",
            Vec::new(),
            vec![OoxmlNode::Element(new_child)],
        );
        let at = fallback_idx.unwrap_or(out.len());
        out.insert(at, OoxmlNode::Element(new_run));
        inserted = true;
    }
    Ok((out, inserted))
}

pub(super) fn insert_atom_into_children(
    children: &[OoxmlNode],
    offset: usize,
    atom: &InlineAtomInsert<'_>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Vec<OoxmlNode>, StoreRejection> {
    let (out, _) = insert_atom_into_children_inner(children, offset, atom, builder, alloc, 0)?;
    Ok(out)
}
