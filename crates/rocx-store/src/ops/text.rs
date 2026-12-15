//! Text, break, split/join, block deletion, and story replacement operations.

use std::sync::Arc;

use rocx_contracts::{NodeId, PartId};

use crate::errors::StoreRejection;
use crate::namespaces::XmlNamespace;
use crate::ops::sdt::{
    ancestor_data_bound_sdt_resolvable, sdt_binding_is_resolvable, sync_bound_sdts_for_paragraph,
};
use crate::ops::{
    AppliedOpSummary, ImpactClass, TreeDocOp, WmlBuilder, ancestor_sdt_lock,
    clone_ppr_without_sect_pr, clone_subtree_fresh_ids, collect_subtree_ids,
    commit_part_to_package, find_element_indexed, find_ppr, find_rpr, is_ppr, is_rpr,
    ppr_has_revision_markup, replace_element_in_part, sdt_own_lock_state, subtree_has_locked_sdt,
    subtree_has_revision_markup, validate_non_empty_xml,
};
use crate::package::OoxmlPackage;
use crate::revision_view::paragraph_touches_revision_span;
use crate::tree::{NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode, OoxmlPart, PartIndex};
use crate::xml_util::is_valid_xml_text;

const MAX_INLINE_DEPTH: usize = 32;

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

fn is_one_unit_generic(elem: &OoxmlElement) -> bool {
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

fn is_transparent_generic(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::Generic
        && elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "r" | "ins" | "moveTo" | "smartTag" | "dir" | "bdo" | "customXml"
        )
}

fn is_unit_atom(elem: &OoxmlElement) -> bool {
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

fn concat_text_children(elem: &OoxmlElement) -> String {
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

fn is_inline_sdt_locked_for_ctx(
    ctx: Option<(&OoxmlPackage, &OoxmlPart, &PartIndex)>,
    sdt: &OoxmlElement,
) -> bool {
    let lock = sdt_own_lock_state(sdt);
    if lock.content_locked || lock.wrapper_locked {
        return true;
    }
    lock.data_bound
        && !ctx.is_some_and(|(pkg, part, index)| sdt_binding_is_resolvable(pkg, part, index, sdt.id))
}

fn touches_inline_span(q_start: usize, q_end: usize, s_start: usize, s_end: usize) -> bool {
    if q_start == q_end {
        s_start <= q_start && q_start <= s_end
    } else {
        q_start < s_end && q_end > s_start
    }
}

fn walk_inline_lock_check(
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

fn check_inline_range_not_locked_ctx(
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

fn require_paragraph_editable_in_pkg<'a>(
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

#[derive(Clone)]
enum InlineAtomInsert<'a> {
    Text(&'a str),
    Tab,
    HardBreak,
    PageBreak,
}

impl InlineAtomInsert<'_> {
    fn build_run_children(
        &self,
        builder: &WmlBuilder,
        alloc: &mut NodeIdAllocator,
    ) -> Arc<OoxmlElement> {
        match self {
            Self::Text(s) => builder.text_elem(alloc, s),
            Self::Tab => builder.elem(alloc.alloc(), NodeKind::Tab, "tab", Vec::new(), Vec::new()),
            Self::HardBreak => builder.elem(
                alloc.alloc(),
                NodeKind::HardBreak,
                "br",
                Vec::new(),
                Vec::new(),
            ),
            Self::PageBreak => builder.elem(
                alloc.alloc(),
                NodeKind::HardBreak,
                "br",
                vec![builder.attr("type", "page")],
                Vec::new(),
            ),
        }
    }
}

fn insert_atom_into_run(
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

fn run_has_non_text_markup(run: &OoxmlElement) -> bool {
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

fn is_editable_text_run(run: &OoxmlElement) -> bool {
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

fn insert_atom_into_children_inner(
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

fn insert_atom_into_children(
    children: &[OoxmlNode],
    offset: usize,
    atom: &InlineAtomInsert<'_>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Vec<OoxmlNode>, StoreRejection> {
    let (out, _) = insert_atom_into_children_inner(children, offset, atom, builder, alloc, 0)?;
    Ok(out)
}

fn delete_range_from_run(
    run: &Arc<OoxmlElement>,
    del_start: usize,
    del_end: usize,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Option<Arc<OoxmlElement>>, StoreRejection> {
    let mut cursor = 0usize;
    let mut out = Vec::with_capacity(run.children.len());
    let mut kept_non_rpr = false;

    for child in &run.children {
        let Some(ce) = child.as_element() else {
            out.push(child.clone());
            continue;
        };
        if is_rpr(ce) {
            out.push(child.clone());
            continue;
        }
        if is_skipped_inline(ce) {
            out.push(child.clone());
            kept_non_rpr = true;
            continue;
        }
        if ce.kind == NodeKind::Text {
            let text = concat_text_children(ce);
            let len = text.encode_utf16().count();
            let c_start = cursor;
            let c_end = cursor + len;
            cursor = c_end;
            if del_end <= c_start || del_start >= c_end {
                out.push(child.clone());
                kept_non_rpr = true;
                continue;
            }
            let clip_s = del_start.saturating_sub(c_start);
            let clip_e = (del_end - c_start).min(len);
            let b_s = utf16_offset_to_byte_offset(&text, clip_s)?;
            let b_e = utf16_offset_to_byte_offset(&text, clip_e)?;
            let mut remaining = String::with_capacity(text.len() - (b_e - b_s));
            remaining.push_str(&text[..b_s]);
            remaining.push_str(&text[b_e..]);
            if !remaining.is_empty() {
                out.push(OoxmlNode::Element(builder.text_elem(alloc, &remaining)));
                kept_non_rpr = true;
            }
        } else {
            let len = elem_utf16_len(ce);
            let c_start = cursor;
            let c_end = cursor + len;
            cursor = c_end;
            if del_start <= c_start && c_end <= del_end && len > 0 {
                continue;
            }
            out.push(child.clone());
            kept_non_rpr = true;
        }
    }

    if kept_non_rpr {
        Ok(Some(run.with_children(out)))
    } else {
        Ok(None)
    }
}

pub(crate) fn delete_range_from_children(
    children: &[OoxmlNode],
    del_start: usize,
    del_end: usize,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Vec<OoxmlNode>, StoreRejection> {
    let mut cursor = 0usize;
    let mut out = Vec::with_capacity(children.len());

    for child in children {
        let Some(ce) = child.as_element() else {
            out.push(child.clone());
            continue;
        };
        if is_skipped_inline(ce) {
            out.push(child.clone());
            continue;
        }
        let len = elem_utf16_len(ce);
        let c_start = cursor;
        let c_end = cursor + len;
        cursor = c_end;

        if del_end <= c_start || del_start >= c_end {
            out.push(child.clone());
            continue;
        }

        if is_run_like(ce) {
            let local_s = del_start.saturating_sub(c_start);
            let local_e = (del_end - c_start).min(len);
            if let Some(updated) = delete_range_from_run(ce, local_s, local_e, builder, alloc)? {
                out.push(OoxmlNode::Element(updated));
            }
        } else if ce.kind == NodeKind::Hyperlink
            || ce.kind == NodeKind::FldSimple
            || is_transparent_inline_wrapper(ce)
        {
            let local_s = del_start.saturating_sub(c_start);
            let local_e = (del_end - c_start).min(len);
            let nested =
                delete_range_from_children(&ce.children, local_s, local_e, builder, alloc)?;
            if nested.iter().any(|n| {
                n.as_element()
                    .is_some_and(|e| elem_utf16_len(e) > 0 || is_skipped_inline(e))
            }) {
                out.push(OoxmlNode::Element(ce.with_children(nested)));
            }
        } else if (ce.kind == NodeKind::ContentControl || ce.is_wml("sdt"))
            && let Some(content_idx) = sdt_content_index(ce)
            && let Some(content) = ce.children[content_idx].as_element()
        {
            let local_s = del_start.saturating_sub(c_start);
            let local_e = (del_end - c_start).min(len);
            let nested =
                delete_range_from_children(&content.children, local_s, local_e, builder, alloc)?;
            let mut next_sdt_children = ce.children.to_vec();
            next_sdt_children[content_idx] = OoxmlNode::Element(content.with_children(nested));
            out.push(OoxmlNode::Element(ce.with_children(next_sdt_children)));
        } else if is_unit_atom(ce) && del_start <= c_start && c_end <= del_end {
            continue;
        } else {
            out.push(child.clone());
        }
    }

    Ok(out)
}

/// Splits any `<w:r>` straddling `split_offset` so `split_offset` lands on a run boundary.
pub(crate) fn split_paragraph_runs_at(
    paragraph: &Arc<OoxmlElement>,
    split_offset: usize,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    split_paragraph_runs_at_mode(paragraph, split_offset, false, builder, alloc)
}

/// Like [`split_paragraph_runs_at`], also descending into `<w:ins>` and `<w:moveTo>` wrappers.
pub(crate) fn split_paragraph_runs_at_tracked(
    paragraph: &Arc<OoxmlElement>,
    split_offset: usize,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    split_paragraph_runs_at_mode(paragraph, split_offset, true, builder, alloc)
}

fn split_paragraph_runs_at_mode(
    paragraph: &Arc<OoxmlElement>,
    split_offset: usize,
    descend_revisions: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    if split_offset == 0 || split_offset >= paragraph_utf16_len(paragraph) {
        return Ok(Arc::clone(paragraph));
    }
    let next_children = split_children_at_mode(
        &paragraph.children,
        split_offset,
        descend_revisions,
        builder,
        alloc,
    )?;
    Ok(paragraph.with_children(next_children))
}

fn is_tracked_split_wrapper(elem: &OoxmlElement, descend_revisions: bool) -> bool {
    descend_revisions
        && (matches!(
            elem.kind,
            NodeKind::RevisionInsert | NodeKind::RevisionMoveTo
        ) || (elem.kind == NodeKind::Generic
            && elem.namespace == XmlNamespace::Wml
            && matches!(elem.local_name.as_ref(), "ins" | "moveTo")))
}

fn split_children_at_mode(
    children: &[OoxmlNode],
    split_offset: usize,
    descend_revisions: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Vec<OoxmlNode>, StoreRejection> {
    let mut cursor = 0usize;
    let mut out = Vec::with_capacity(children.len() + 1);

    for child in children {
        let Some(ce) = child.as_element() else {
            out.push(child.clone());
            continue;
        };
        if is_skipped_inline(ce) {
            out.push(child.clone());
            continue;
        }
        let len = elem_utf16_len(ce);
        let c_start = cursor;
        let c_end = cursor + len;
        cursor = c_end;

        if split_offset <= c_start || split_offset >= c_end {
            out.push(child.clone());
            continue;
        }

        let local_split = split_offset - c_start;
        if is_run_like(ce) {
            let (left_run, right_run) = split_run_node(ce, local_split, builder, alloc)?;
            if let Some(lr) = left_run {
                out.push(OoxmlNode::Element(lr));
            }
            if let Some(rr) = right_run {
                out.push(OoxmlNode::Element(rr));
            }
        } else if ce.kind == NodeKind::Hyperlink
            || ce.kind == NodeKind::FldSimple
            || is_transparent_inline_wrapper(ce)
            || is_tracked_split_wrapper(ce, descend_revisions)
        {
            let split_nested = split_children_at_mode(
                &ce.children,
                local_split,
                descend_revisions,
                builder,
                alloc,
            )?;
            out.push(OoxmlNode::Element(ce.with_children(split_nested)));
        } else if (ce.kind == NodeKind::ContentControl || ce.is_wml("sdt"))
            && let Some(content_idx) = sdt_content_index(ce)
            && let Some(content) = ce.children[content_idx].as_element()
        {
            let split_nested = split_children_at_mode(
                &content.children,
                local_split,
                descend_revisions,
                builder,
                alloc,
            )?;
            let mut next_sdt_children = ce.children.to_vec();
            next_sdt_children[content_idx] =
                OoxmlNode::Element(content.with_children(split_nested));
            out.push(OoxmlNode::Element(ce.with_children(next_sdt_children)));
        } else {
            out.push(child.clone());
        }
    }
    Ok(out)
}

type SplitPair = (Option<Arc<OoxmlElement>>, Option<Arc<OoxmlElement>>);

pub(crate) fn split_run_node(
    run: &Arc<OoxmlElement>,
    local_split: usize,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<SplitPair, StoreRejection> {
    let rpr = find_rpr(run).map(|(_, elem)| elem);
    let mut left_content = Vec::new();
    let mut right_content = Vec::new();
    let mut cursor = 0usize;

    for child in &run.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if is_rpr(ce) {
            continue;
        }
        if is_skipped_inline(ce) {
            if cursor <= local_split {
                left_content.push(child.clone());
            } else {
                right_content.push(child.clone());
            }
            continue;
        }
        if ce.kind == NodeKind::Text {
            let full = concat_text_children(ce);
            let len = full.encode_utf16().count();
            let c_start = cursor;
            let c_end = cursor + len;
            cursor = c_end;
            if c_end <= local_split {
                left_content.push(child.clone());
            } else if c_start >= local_split {
                right_content.push(child.clone());
            } else {
                let byte_pos = utf16_offset_to_byte_offset(&full, local_split - c_start)?;
                let left_txt = &full[..byte_pos];
                let right_txt = &full[byte_pos..];
                if !left_txt.is_empty() {
                    left_content.push(OoxmlNode::Element(builder.text_elem(alloc, left_txt)));
                }
                if !right_txt.is_empty() {
                    right_content.push(OoxmlNode::Element(builder.text_elem(alloc, right_txt)));
                }
            }
        } else {
            let len = elem_utf16_len(ce);
            if cursor + len <= local_split {
                left_content.push(child.clone());
            } else {
                right_content.push(child.clone());
            }
            cursor += len;
        }
    }

    let left_run = if left_content.is_empty() {
        None
    } else {
        let mut children = Vec::with_capacity(left_content.len() + 1);
        if let Some(prop) = rpr {
            children.push(OoxmlNode::Element(Arc::clone(prop)));
        }
        children.extend(left_content);
        Some(run.with_children(children))
    };

    let right_run = if right_content.is_empty() {
        None
    } else {
        let mut children = Vec::with_capacity(right_content.len() + 1);
        if let Some(prop) = rpr {
            children.push(OoxmlNode::Element(clone_subtree_fresh_ids(prop, alloc)));
        }
        children.extend(right_content);
        Some(Arc::new(OoxmlElement {
            id: alloc.alloc(),
            kind: run.kind,
            prefix_tag: run.prefix_tag,
            namespace: run.namespace.clone(),
            local_name: Arc::clone(&run.local_name),
            meta: run.meta.clone(),
            attributes: run.attributes.clone(),
            children: children.into_boxed_slice(),
        }))
    };

    Ok((left_run, right_run))
}

fn apply_insert_atom(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    paragraph_id: NodeId,
    offset: usize,
    atom: &InlineAtomInsert<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if let InlineAtomInsert::Text(s) = atom {
        validate_inline_plain_text("text", s)?;
    }

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para =
        require_paragraph_editable_in_pkg(pkg, &part, index, paragraph_id, offset, offset)?;
    let builder = WmlBuilder::for_part(&part);
    let next_children = insert_atom_into_children(&para.children, offset, atom, &builder, alloc)?;
    let updated_para = para.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    let mut touched_parts = vec![target_part.clone()];
    sync_bound_sdts_for_paragraph(pkg, index, target_part, paragraph_id, &mut touched_parts)?;

    let impact = match atom {
        InlineAtomInsert::PageBreak => ImpactClass::FlowStructural,
        _ => ImpactClass::TextLocal,
    };
    Ok(AppliedOpSummary {
        impact,
        dirty_nodes: vec![paragraph_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

fn apply_delete_text(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    paragraph_id: NodeId,
    start: usize,
    end: usize,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if start >= end {
        return Err(StoreRejection::InvalidArgs(
            "DeleteText requires start < end".to_owned(),
        ));
    }
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_editable_in_pkg(pkg, &part, index, paragraph_id, start, end)?;
    let builder = WmlBuilder::for_part(&part);
    let next_children = delete_range_from_children(&para.children, start, end, &builder, alloc)?;
    let updated_para = para.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    let mut touched_parts = vec![target_part.clone()];
    sync_bound_sdts_for_paragraph(pkg, index, target_part, paragraph_id, &mut touched_parts)?;

    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes: vec![paragraph_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

fn build_tail_ppr(
    head_ppr: Option<&Arc<OoxmlElement>>,
    tail_style_id: Option<&str>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Option<Arc<OoxmlElement>> {
    let mut base_children: Vec<OoxmlNode> = head_ppr
        .and_then(|p| clone_ppr_without_sect_pr(p, alloc))
        .map_or_else(Vec::new, |p| p.children.to_vec());

    // Preserve head paragraph's trailing w:sectPr on the tail (matches Word section split).
    if let Some(sect_pr) = head_ppr.and_then(|p| {
        p.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("sectPr"))
    }) {
        base_children.push(OoxmlNode::Element(Arc::clone(sect_pr)));
    }

    if let Some(style_id) = tail_style_id {
        base_children.retain(|n| n.as_element().is_none_or(|e| !e.is_wml("pStyle")));
        let pstyle = builder.generic_wml(
            alloc.alloc(),
            "pStyle",
            vec![builder.attr("val", style_id)],
            Vec::new(),
        );
        base_children.insert(0, OoxmlNode::Element(pstyle));
    }

    if base_children.is_empty() {
        return None;
    }

    Some(builder.elem(
        alloc.alloc(),
        NodeKind::ParagraphProperties,
        "pPr",
        Vec::new(),
        base_children,
    ))
}

pub(crate) fn split_inline_sdt_mode(
    sdt: &Arc<OoxmlElement>,
    local_split: usize,
    descend_revisions: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<SplitPair, StoreRejection> {
    let Some(content_idx) = sdt_content_index(sdt) else {
        return Ok((Some(Arc::clone(sdt)), None));
    };
    let Some(content) = sdt.children[content_idx].as_element() else {
        return Ok((Some(Arc::clone(sdt)), None));
    };
    let (left_c, right_c) =
        split_container_at_mode(content, local_split, descend_revisions, builder, alloc)?;
    let left = left_c.map(|lc| {
        let mut children = sdt.children.to_vec();
        children[content_idx] = OoxmlNode::Element(lc);
        sdt.with_children(children)
    });
    let right = right_c.map(|rc| {
        let mut children = Vec::with_capacity(sdt.children.len());
        for (idx, child) in sdt.children.iter().enumerate() {
            if idx == content_idx {
                children.push(OoxmlNode::Element(rc.clone()));
            } else if let Some(ce) = child.as_element() {
                children.push(OoxmlNode::Element(clone_subtree_fresh_ids(ce, alloc)));
            }
        }
        Arc::new(OoxmlElement {
            id: alloc.alloc(),
            kind: sdt.kind,
            prefix_tag: sdt.prefix_tag,
            namespace: sdt.namespace.clone(),
            local_name: Arc::clone(&sdt.local_name),
            meta: sdt.meta.clone(),
            attributes: sdt.attributes.clone(),
            children: children.into_boxed_slice(),
        })
    });
    Ok((left, right))
}

pub(crate) fn split_container_at_mode(
    container: &Arc<OoxmlElement>,
    local_split: usize,
    descend_revisions: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<SplitPair, StoreRejection> {
    let pre = split_children_at_mode(
        &container.children,
        local_split,
        descend_revisions,
        builder,
        alloc,
    )?;
    let mut left_children = Vec::new();
    let mut right_children = Vec::new();
    let mut cursor = 0usize;
    for node in pre {
        let Some(ce) = node.as_element() else {
            continue;
        };
        let len = elem_utf16_len(ce);
        if cursor + len <= local_split {
            left_children.push(node);
        } else if cursor >= local_split {
            right_children.push(node);
        } else if ce.kind == NodeKind::Hyperlink
            || ce.kind == NodeKind::FldSimple
            || is_transparent_inline_wrapper(ce)
            || is_tracked_split_wrapper(ce, descend_revisions)
        {
            let (l, r) = split_container_at_mode(
                ce,
                local_split - cursor,
                descend_revisions,
                builder,
                alloc,
            )?;
            if let Some(le) = l {
                left_children.push(OoxmlNode::Element(le));
            }
            if let Some(re) = r {
                right_children.push(OoxmlNode::Element(re));
            }
        } else if ce.kind == NodeKind::ContentControl || ce.is_wml("sdt") {
            let (l, r) =
                split_inline_sdt_mode(ce, local_split - cursor, descend_revisions, builder, alloc)?;
            if let Some(le) = l {
                left_children.push(OoxmlNode::Element(le));
            }
            if let Some(re) = r {
                right_children.push(OoxmlNode::Element(re));
            }
        } else {
            left_children.push(node);
        }
        cursor += len;
    }
    let left = (!left_children.is_empty()).then(|| container.with_children(left_children));
    let right = (!right_children.is_empty()).then(|| {
        Arc::new(OoxmlElement {
            id: alloc.alloc(),
            kind: container.kind,
            prefix_tag: container.prefix_tag,
            namespace: container.namespace.clone(),
            local_name: Arc::clone(&container.local_name),
            meta: container.meta.clone(),
            attributes: container.attributes.clone(),
            children: right_children.into_boxed_slice(),
        })
    });
    Ok((left, right))
}

fn apply_split_paragraph(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    paragraph_id: NodeId,
    offset: usize,
    tail_style_id: Option<&str>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if let Some(style_id) = tail_style_id {
        validate_non_empty_xml("tail_style_id", style_id)?;
    }
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_editable(&part, index, paragraph_id, offset, offset, true)?;
    if ppr_has_revision_markup(para) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let parent_id = index
        .parent_of(paragraph_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let loc = index
        .location(paragraph_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let parent =
        find_element_indexed(&part, index, parent_id).ok_or(StoreRejection::NodeNotFound)?;

    let builder = WmlBuilder::for_part(&part);
    let head_ppr_orig = find_ppr(para).map(|(_, p)| Arc::clone(p));
    let tail_ppr = build_tail_ppr(head_ppr_orig.as_ref(), tail_style_id, &builder, alloc);

    let mut head_children: Vec<OoxmlNode> = Vec::new();
    if let Some(ppr) = head_ppr_orig
        .as_ref()
        .and_then(|p| clone_ppr_without_sect_pr(p, alloc))
    {
        head_children.push(OoxmlNode::Element(ppr));
    }
    let mut tail_children: Vec<OoxmlNode> = Vec::new();
    if let Some(ppr) = tail_ppr {
        tail_children.push(OoxmlNode::Element(ppr));
    }

    let mut cursor = 0usize;
    for child in &para.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if is_ppr(ce) {
            continue;
        }
        let len = elem_utf16_len(ce);
        let c_start = cursor;
        let c_end = cursor + len;
        cursor = c_end;

        if len == 0 {
            if c_start <= offset {
                head_children.push(child.clone());
            } else {
                tail_children.push(child.clone());
            }
            continue;
        }
        if c_end <= offset {
            head_children.push(child.clone());
        } else if c_start >= offset {
            tail_children.push(child.clone());
        } else if is_run_like(ce) {
            let (left, right) = split_run_node(ce, offset - c_start, &builder, alloc)?;
            if let Some(l) = left {
                head_children.push(OoxmlNode::Element(l));
            }
            if let Some(r) = right {
                tail_children.push(OoxmlNode::Element(r));
            }
        } else if ce.kind == NodeKind::Hyperlink
            || ce.kind == NodeKind::FldSimple
            || is_transparent_inline_wrapper(ce)
        {
            let (left, right) =
                split_container_at_mode(ce, offset - c_start, false, &builder, alloc)?;
            if let Some(l) = left {
                head_children.push(OoxmlNode::Element(l));
            }
            if let Some(r) = right {
                tail_children.push(OoxmlNode::Element(r));
            }
        } else if ce.kind == NodeKind::ContentControl || ce.is_wml("sdt") {
            let (left, right) =
                split_inline_sdt_mode(ce, offset - c_start, false, &builder, alloc)?;
            if let Some(l) = left {
                head_children.push(OoxmlNode::Element(l));
            }
            if let Some(r) = right {
                tail_children.push(OoxmlNode::Element(r));
            }
        } else {
            head_children.push(child.clone());
        }
    }

    let tail_id = alloc.alloc();
    let head_para = para.with_children(head_children);
    let tail_para = builder.elem(tail_id, NodeKind::Paragraph, "p", Vec::new(), tail_children);

    let mut next_parent_children = parent.children.to_vec();
    next_parent_children[loc.child_index] = OoxmlNode::Element(head_para);
    next_parent_children.insert(loc.child_index + 1, OoxmlNode::Element(tail_para));
    let updated_parent = parent.with_children(next_parent_children);
    let updated_part = replace_element_in_part(&part, index, parent_id, updated_parent)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![paragraph_id],
        created_nodes: vec![tail_id],
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(crate) fn merge_joined_ppr(
    first: &OoxmlElement,
    second: &OoxmlElement,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Option<Arc<OoxmlElement>> {
    let second_sect = find_ppr(second).and_then(|(_, ppr)| {
        ppr.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("sectPr"))
            .cloned()
    });
    let mut merged_children = find_ppr(first)
        .and_then(|(_, ppr)| clone_ppr_without_sect_pr(ppr, alloc))
        .map_or_else(Vec::new, |ppr| ppr.children.to_vec());

    if let Some(sect) = second_sect {
        let insert_at = merged_children
            .iter()
            .position(|c| c.as_element().is_some_and(|e| e.is_wml("pPrChange")))
            .unwrap_or(merged_children.len());
        merged_children.insert(insert_at, OoxmlNode::Element(sect));
    }

    if merged_children.is_empty() {
        return None;
    }

    Some(builder.elem(
        find_ppr(first).map_or_else(|| alloc.alloc(), |(_, p)| p.id),
        NodeKind::ParagraphProperties,
        "pPr",
        Vec::new(),
        merged_children,
    ))
}

fn apply_join_paragraphs(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    first_id: NodeId,
    second_id: NodeId,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if first_id == second_id {
        return Err(StoreRejection::NotAdjacentSiblings);
    }
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let loc1 = index
        .location(first_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let loc2 = index
        .location(second_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    if loc1.parent != loc2.parent
        || loc1.parent.is_none()
        || loc1.child_index + 1 != loc2.child_index
    {
        return Err(StoreRejection::NotAdjacentSiblings);
    }
    let parent_id = loc1.parent.ok_or(StoreRejection::NotAdjacentSiblings)?;

    let first = find_element_indexed(&part, index, first_id).ok_or(StoreRejection::NodeNotFound)?;
    let second =
        find_element_indexed(&part, index, second_id).ok_or(StoreRejection::NodeNotFound)?;
    if first.kind != NodeKind::Paragraph || second.kind != NodeKind::Paragraph {
        return Err(StoreRejection::InvalidOperation(
            "JoinParagraphs requires two paragraphs".to_owned(),
        ));
    }

    if subtree_has_revision_markup(first) || subtree_has_revision_markup(second) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let lock1 = ancestor_sdt_lock(&part, index, first_id);
    let lock2 = ancestor_sdt_lock(&part, index, second_id);
    if lock1.content_locked
        || lock1.data_bound
        || lock2.content_locked
        || lock2.data_bound
        || subtree_has_locked_sdt(first)
        || subtree_has_locked_sdt(second)
    {
        return Err(StoreRejection::ContentControlLocked);
    }

    let builder = WmlBuilder::for_part(&part);
    let mut joined_children = Vec::new();
    if let Some(ppr) = merge_joined_ppr(first, second, &builder, alloc) {
        joined_children.push(OoxmlNode::Element(ppr));
    }
    for c in &first.children {
        if c.as_element().is_some_and(|e| is_ppr(e)) {
            continue;
        }
        joined_children.push(c.clone());
    }
    for c in &second.children {
        if c.as_element().is_some_and(|e| is_ppr(e)) {
            continue;
        }
        joined_children.push(c.clone());
    }

    let merged_first = first.with_children(joined_children);
    let parent =
        find_element_indexed(&part, index, parent_id).ok_or(StoreRejection::NodeNotFound)?;
    let mut next_parent_children = parent.children.to_vec();
    next_parent_children[loc1.child_index] = OoxmlNode::Element(merged_first);
    next_parent_children.remove(loc2.child_index);

    let updated_parent = parent.with_children(next_parent_children);
    let updated_part = replace_element_in_part(&part, index, parent_id, updated_parent)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![first_id],
        created_nodes: Vec::new(),
        deleted_nodes: vec![second_id],
        touched_parts: vec![target_part.clone()],
    })
}

pub(crate) fn contains_section_mark(elem: &OoxmlElement) -> bool {
    if elem.kind == NodeKind::Paragraph {
        return find_ppr(elem).is_some_and(|(_, ppr)| {
            ppr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|c| c.is_wml("sectPr"))
        });
    }
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|e| contains_section_mark(e))
}

fn count_flattened_blocks(children: &[OoxmlNode], excluded: NodeId) -> (usize, Option<NodeKind>) {
    let mut count = 0usize;
    let mut last_kind = None;
    for child in children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.id == excluded {
            continue;
        }
        if matches!(ce.kind, NodeKind::Paragraph | NodeKind::Table) {
            count += 1;
            last_kind = Some(ce.kind);
        } else if (ce.kind == NodeKind::ContentControl || ce.is_wml("sdt"))
            && let Some(content) = ce
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| {
                    c.kind == NodeKind::ContentControlContent
                        || (c.kind == NodeKind::Generic && c.is_wml("sdtContent"))
                })
        {
            let (sub_cnt, sub_last) = count_flattened_blocks(&content.children, excluded);
            count += sub_cnt;
            if sub_last.is_some() {
                last_kind = sub_last;
            }
        }
    }
    (count, last_kind)
}

fn apply_delete_block(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    block_id: NodeId,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let loc = index
        .location(block_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let parent_id = loc.parent.ok_or(StoreRejection::InvalidOperation(
        "cannot delete part root".to_owned(),
    ))?;
    let block = find_element_indexed(&part, index, block_id).ok_or(StoreRejection::NodeNotFound)?;
    if !matches!(
        block.kind,
        NodeKind::Paragraph | NodeKind::Table | NodeKind::TableRow
    ) {
        return Err(StoreRejection::InvalidOperation(
            "DeleteBlock requires paragraph, table, or tableRow".to_owned(),
        ));
    }

    if subtree_has_revision_markup(block) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let lock = ancestor_sdt_lock(&part, index, block_id);
    if lock.content_locked
        || lock.wrapper_locked
        || lock.data_bound
        || subtree_has_locked_sdt(block)
    {
        return Err(StoreRejection::ContentControlLocked);
    }
    let parent =
        find_element_indexed(&part, index, parent_id).ok_or(StoreRejection::NodeNotFound)?;
    let doomed = check_block_subtree_removable(&part, index, block, parent_id, loc.story_root)?;

    let mut next_children = parent.children.to_vec();
    next_children.remove(loc.child_index);
    let updated_parent = parent.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, parent_id, updated_parent)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![parent_id],
        created_nodes: Vec::new(),
        deleted_nodes: doomed,
        touched_parts: vec![target_part.clone()],
    })
}

fn enclosing_non_sdt_container<'a>(
    part: &'a OoxmlPart,
    index: &PartIndex,
    start_parent_id: NodeId,
) -> Option<&'a Arc<OoxmlElement>> {
    let mut cur = Some(start_parent_id);
    let mut steps = 0usize;
    while let Some(pid) = cur {
        steps += 1;
        if steps > 1024 {
            break;
        }
        let elem = find_element_indexed(part, index, pid)?;
        if matches!(
            elem.kind,
            NodeKind::ContentControlContent | NodeKind::ContentControl
        ) || elem.is_wml("sdtContent")
            || elem.is_wml("sdt")
        {
            cur = index.parent_of(pid);
            continue;
        }
        return Some(elem);
    }
    None
}

pub(crate) fn is_story_root_elem(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::Body | NodeKind::Note | NodeKind::Comment
    ) || elem.is_wml("hdr")
        || elem.is_wml("ftr")
        || elem.is_wml("txbxContent")
}

fn apply_replace_story_blocks(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    story_root_id: NodeId,
    paragraphs: &[String],
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if paragraphs.is_empty() {
        return Err(StoreRejection::BlockRequired);
    }
    for line in paragraphs {
        validate_inline_plain_text("paragraph", line)?;
    }
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let story_root =
        find_element_indexed(&part, index, story_root_id).ok_or(StoreRejection::NodeNotFound)?;
    if !is_story_root_elem(story_root) {
        return Err(StoreRejection::InvalidArgs(
            "target node is not a story root".to_owned(),
        ));
    }
    if subtree_has_revision_markup(story_root) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    if subtree_has_locked_sdt(story_root) {
        return Err(StoreRejection::ContentControlLocked);
    }

    let builder = WmlBuilder::for_part(&part);
    let body_sect_pr = if story_root.kind == NodeKind::Body {
        story_root
            .children
            .iter()
            .rev()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("sectPr"))
            .cloned()
    } else {
        None
    };

    let mut deleted = Vec::new();
    for child in &story_root.children {
        if let Some(ce) = child.as_element() {
            if body_sect_pr.as_ref().is_some_and(|s| s.id == ce.id) {
                continue;
            }
            collect_subtree_ids(ce, &mut deleted);
        }
    }

    let mut next_children = Vec::with_capacity(paragraphs.len() + 1);
    let mut created = Vec::with_capacity(paragraphs.len());
    for line in paragraphs {
        let p_id = alloc.alloc();
        created.push(p_id);
        let p_children = if line.is_empty() {
            Vec::new()
        } else {
            let t = builder.text_elem(alloc, line);
            let run = builder.elem(
                alloc.alloc(),
                NodeKind::Run,
                "r",
                Vec::new(),
                vec![OoxmlNode::Element(t)],
            );
            vec![OoxmlNode::Element(run)]
        };
        let para = builder.elem(p_id, NodeKind::Paragraph, "p", Vec::new(), p_children);
        next_children.push(OoxmlNode::Element(para));
    }
    if let Some(sect_pr) = body_sect_pr {
        next_children.push(OoxmlNode::Element(sect_pr));
    }

    let updated_root = story_root.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, story_root_id, updated_root)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![story_root_id],
        created_nodes: created,
        deleted_nodes: deleted,
        touched_parts: vec![target_part.clone()],
    })
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct InlineInsertOptions {
    pub allow_inside_hyperlink: bool,
    pub allow_inside_sdt: bool,
}

fn insert_nodes_into_children_inner(
    children: &[OoxmlNode],
    offset: usize,
    nodes: &[OoxmlNode],
    opts: InlineInsertOptions,
    depth: usize,
) -> Result<(Vec<OoxmlNode>, bool), StoreRejection> {
    if depth > MAX_INLINE_DEPTH {
        return Ok((children.to_vec(), false));
    }
    let mut cursor = 0usize;
    let mut field_depth = 0usize;
    let mut inserted = false;
    let mut out = Vec::with_capacity(children.len() + nodes.len());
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
            let c_end = c_start + len;
            let prev_fd = field_depth;
            update_field_depth_for_run(ce, &mut field_depth);
            out.push(child.clone());
            cursor = c_end;
            if c_start < offset && offset < c_end {
                return Err(StoreRejection::InvalidOperation(
                    "cannot insert inside unsplit run".to_owned(),
                ));
            }
            if c_end == offset && field_depth == 0 && (offset > 0 || prev_fd == 0) {
                fallback_idx = Some(out.len());
            }
            continue;
        }
        if is_skipped_inline(ce) {
            out.push(child.clone());
            continue;
        }

        let len = elem_utf16_len(ce);
        let c_start = cursor;
        let c_end = c_start + len;
        let strictly_inside = c_start < offset && offset < c_end;

        if strictly_inside && field_depth == 0 {
            if ce.kind == NodeKind::Hyperlink {
                if !opts.allow_inside_hyperlink {
                    return Err(StoreRejection::InvalidOperation(
                        "cannot insert this element inside a hyperlink".to_owned(),
                    ));
                }
                let (nested, did) = insert_nodes_into_children_inner(
                    &ce.children,
                    offset - c_start,
                    nodes,
                    opts,
                    depth + 1,
                )?;
                out.push(OoxmlNode::Element(ce.with_children(nested)));
                inserted = did;
            } else if (ce.kind == NodeKind::ContentControl || ce.is_wml("sdt"))
                && let Some(content_idx) = sdt_content_index(ce)
                && let Some(content) = ce.children[content_idx].as_element()
            {
                if !opts.allow_inside_sdt {
                    return Err(StoreRejection::InvalidOperation(
                        "cannot insert this element inside a content control".to_owned(),
                    ));
                }
                let (nested, did) = insert_nodes_into_children_inner(
                    &content.children,
                    offset - c_start,
                    nodes,
                    opts,
                    depth + 1,
                )?;
                let mut next_sdt = ce.children.to_vec();
                next_sdt[content_idx] = OoxmlNode::Element(content.with_children(nested));
                out.push(OoxmlNode::Element(ce.with_children(next_sdt)));
                inserted = did;
            } else if is_transparent_inline_wrapper(ce) {
                let (nested, did) = insert_nodes_into_children_inner(
                    &ce.children,
                    offset - c_start,
                    nodes,
                    opts,
                    depth + 1,
                )?;
                out.push(OoxmlNode::Element(ce.with_children(nested)));
                inserted = did;
            } else {
                return Err(StoreRejection::InvalidOperation(
                    "cannot insert inside a field or atomic element".to_owned(),
                ));
            }
        } else {
            out.push(child.clone());
        }

        cursor = c_end;
        if !inserted && cursor == offset && field_depth == 0 && offset > 0 {
            fallback_idx = Some(out.len());
        }
    }

    if !inserted && let Some(at) = fallback_idx {
        out.splice(at..at, nodes.iter().cloned());
        inserted = true;
    }
    Ok((out, inserted))
}

/// Inserts inline elements at UTF-16 `offset` in `para` outside complex fields.
pub(crate) fn insert_inline_nodes_at_offset(
    para: &Arc<OoxmlElement>,
    offset: usize,
    nodes: Vec<OoxmlNode>,
    opts: InlineInsertOptions,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    let split_para = split_paragraph_runs_at(para, offset, builder, alloc)?;
    let (next_children, inserted) =
        insert_nodes_into_children_inner(&split_para.children, offset, &nodes, opts, 0)?;
    if !inserted {
        return Err(StoreRejection::InvalidOperation(
            "cannot insert at target offset inside a complex field".to_owned(),
        ));
    }
    Ok(split_para.with_children(next_children))
}

/// Verifies removing `block` from `parent_id` respects section marks and `BlockRequired` rules.
pub(crate) fn check_block_subtree_removable(
    part: &OoxmlPart,
    index: &PartIndex,
    block: &OoxmlElement,
    parent_id: NodeId,
    story_root_id: NodeId,
) -> Result<Vec<NodeId>, StoreRejection> {
    if contains_section_mark(block) {
        return Err(StoreRejection::InvalidOperation(
            "cannot delete block containing section mark".to_owned(),
        ));
    }
    let parent =
        find_element_indexed(part, index, parent_id).ok_or(StoreRejection::NodeNotFound)?;
    if block.kind == NodeKind::TableRow && parent.kind == NodeKind::Table {
        let rows_left = parent
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.kind == NodeKind::TableRow && e.id != block.id)
            .count();
        if rows_left == 0 {
            return Err(StoreRejection::BlockRequired);
        }
    }
    if let Some(enclosing) = enclosing_non_sdt_container(part, index, parent_id)
        && enclosing.kind == NodeKind::TableCell
    {
        let (blocks_left, _) = count_flattened_blocks(&enclosing.children, block.id);
        if blocks_left == 0 {
            return Err(StoreRejection::BlockRequired);
        }
    }
    let mut doomed = Vec::new();
    collect_subtree_ids(block, &mut doomed);
    let doomed_para_count = index
        .paragraphs()
        .iter()
        .filter(|pid| doomed.contains(pid))
        .count();
    if index.paragraphs().len().saturating_sub(doomed_para_count) == 0 {
        return Err(StoreRejection::BlockRequired);
    }
    if let Some(story_root) = find_element_indexed(part, index, story_root_id) {
        let (story_blocks_left, last_kind) = count_flattened_blocks(&story_root.children, block.id);
        if story_blocks_left == 0 || last_kind == Some(NodeKind::Table) {
            return Err(StoreRejection::BlockRequired);
        }
    }
    Ok(doomed)
}

fn apply_move_body_block_range(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    start_index: usize,
    end_index: usize,
    target_index: usize,
) -> Result<AppliedOpSummary, StoreRejection> {
    if target_part != pkg.main_part_id() {
        return Err(StoreRejection::InvalidOperation(
            "MoveBodyBlockRange only targets main document body".to_owned(),
        ));
    }
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let body = part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Body || e.is_wml("body"))
        .ok_or(StoreRejection::NodeNotFound)?;
    let movable_len = body
        .children
        .iter()
        .position(|n| n.as_element().is_some_and(|e| e.is_wml("sectPr")))
        .unwrap_or(body.children.len());

    if start_index >= end_index {
        return Err(StoreRejection::InvalidArgs(
            "MoveBodyBlockRange requires start_index < end_index".to_owned(),
        ));
    }
    if end_index > movable_len || target_index > movable_len {
        return Err(StoreRejection::InvalidArgs(
            "MoveBodyBlockRange cannot move or cross body sectPr or exceed bounds".to_owned(),
        ));
    }
    if start_index < target_index && target_index < end_index {
        return Err(StoreRejection::InvalidArgs(
            "MoveBodyBlockRange target_index cannot lie inside [start_index, end_index)".to_owned(),
        ));
    }
    if target_index == start_index || target_index == end_index {
        return Ok(AppliedOpSummary {
            impact: ImpactClass::FlowStructural,
            dirty_nodes: Vec::new(),
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: Vec::new(),
        });
    }

    let mut next_children = body.children.to_vec();
    let moved_len = end_index - start_index;
    if target_index < start_index {
        next_children[target_index..end_index].rotate_right(moved_len);
    } else {
        next_children[start_index..target_index].rotate_left(moved_len);
    }
    let updated_body = body.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, body.id, updated_body)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![body.id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(crate) fn apply_text_op(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    op: &TreeDocOp,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    match op {
        TreeDocOp::InsertText {
            paragraph_id,
            offset,
            text,
        } => apply_insert_atom(
            pkg,
            index,
            target_part,
            *paragraph_id,
            *offset,
            &InlineAtomInsert::Text(text),
            alloc,
        ),
        TreeDocOp::DeleteText {
            paragraph_id,
            start,
            end,
        } => apply_delete_text(pkg, index, target_part, *paragraph_id, *start, *end, alloc),
        TreeDocOp::InsertTab {
            paragraph_id,
            offset,
        } => apply_insert_atom(
            pkg,
            index,
            target_part,
            *paragraph_id,
            *offset,
            &InlineAtomInsert::Tab,
            alloc,
        ),
        TreeDocOp::InsertHardBreak {
            paragraph_id,
            offset,
        } => apply_insert_atom(
            pkg,
            index,
            target_part,
            *paragraph_id,
            *offset,
            &InlineAtomInsert::HardBreak,
            alloc,
        ),
        TreeDocOp::InsertPageBreak {
            paragraph_id,
            offset,
        } => apply_insert_atom(
            pkg,
            index,
            target_part,
            *paragraph_id,
            *offset,
            &InlineAtomInsert::PageBreak,
            alloc,
        ),
        TreeDocOp::SplitParagraph {
            paragraph_id,
            offset,
            tail_style_id,
        } => apply_split_paragraph(
            pkg,
            index,
            target_part,
            *paragraph_id,
            *offset,
            tail_style_id.as_deref(),
            alloc,
        ),
        TreeDocOp::JoinParagraphs {
            first_id,
            second_id,
        } => apply_join_paragraphs(pkg, index, target_part, *first_id, *second_id, alloc),
        TreeDocOp::DeleteBlock { block_id } => {
            apply_delete_block(pkg, index, target_part, *block_id)
        }
        TreeDocOp::MoveBodyBlockRange {
            start_index,
            end_index,
            target_index,
        } => apply_move_body_block_range(
            pkg,
            index,
            target_part,
            *start_index,
            *end_index,
            *target_index,
        ),
        TreeDocOp::ReplaceStoryBlocks {
            story_root_id,
            paragraphs,
        } => apply_replace_story_blocks(pkg, index, target_part, *story_root_id, paragraphs, alloc),
        _ => Err(StoreRejection::InvalidOperation(
            "unexpected non-text op in apply_text_op".to_owned(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use rocx_contracts::ResourceLimits;

    use crate::errors::StoreRejection;
    use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, WML_NS};
    use crate::opc::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, write_zip_deterministic,
    };
    use crate::ops::{TreeDocOp, find_element_in_part};
    use crate::package::OoxmlPackage;
    use crate::revision_view::project_final_paragraph_text;
    use crate::store::TreeDocumentStore;
    use crate::tree::{NodeKind, OoxmlNode};

    fn pkg_from_doc_xml(doc_xml: &str) -> OoxmlPackage {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let bytes = write_zip_deterministic(&[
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
        .expect("zip fixture");
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .expect("open fixture")
            .0
    }

    #[test]
    fn handles_field_begin_adjacent_hyperlinks_unlocked_sdts_and_transparent_dir_cleanly() {
        // 1) Inserting at offset 0 before leading fldChar begin inserts before the field, never inside field code.
        let fld_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText>PAGE</w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                <w:r><w:t>1</w:t></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
            </w:p></w:body></w:document>"#
        );
        let mut fld_store = TreeDocumentStore::new(pkg_from_doc_xml(&fld_doc));
        let fld_p = fld_store.index().paragraphs()[0];
        fld_store
            .transact([TreeDocOp::InsertText {
                paragraph_id: fld_p,
                offset: 0,
                text: "Page ".to_owned(),
            }])
            .expect("insert before field");
        let p_elem = find_element_in_part(fld_store.package().main_part(), fld_p).unwrap();
        let first_run = p_elem.children[0].as_element().unwrap();
        assert_eq!(first_run.kind, NodeKind::Run);
        assert!(
            first_run
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|c| c.kind == NodeKind::Text),
            "inserted run must precede leading fldChar begin"
        );
        assert_eq!(project_final_paragraph_text(p_elem), "Page 1");

        // 2) Adjacent hyperlinks: offset between link1 and link2 inserts a run between them, not at paragraph end.
        let link_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p>
                <w:hyperlink w:anchor="a"><w:r><w:t>One</w:t></w:r></w:hyperlink>
                <w:hyperlink w:anchor="b"><w:r><w:t>Two</w:t></w:r></w:hyperlink>
            </w:p></w:body></w:document>"#
        );
        let mut link_store = TreeDocumentStore::new(pkg_from_doc_xml(&link_doc));
        let link_p = link_store.index().paragraphs()[0];
        link_store
            .transact([TreeDocOp::InsertText {
                paragraph_id: link_p,
                offset: 3,
                text: " ".to_owned(),
            }])
            .expect("insert between adjacent hyperlinks");
        let lp = find_element_in_part(link_store.package().main_part(), link_p).unwrap();
        assert_eq!(lp.children.len(), 3);
        assert_eq!(
            lp.children[0].as_element().unwrap().kind,
            NodeKind::Hyperlink
        );
        assert_eq!(lp.children[1].as_element().unwrap().kind, NodeKind::Run);
        assert_eq!(
            lp.children[2].as_element().unwrap().kind,
            NodeKind::Hyperlink
        );

        // 3) Unlocked inline w:sdt and transparent w:dir support InsertText, DeleteText, and SplitParagraph.
        let sdt_dir_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p>
                <w:sdt><w:sdtPr><w:text/></w:sdtPr><w:sdtContent><w:r><w:t>Name</w:t></w:r></w:sdtContent></w:sdt>
                <w:dir w:val="ltr"><w:r><w:t>Dir</w:t></w:r></w:dir>
            </w:p></w:body></w:document>"#
        );
        let mut wrap_store = TreeDocumentStore::new(pkg_from_doc_xml(&sdt_dir_doc));
        let wp = wrap_store.index().paragraphs()[0];
        wrap_store
            .transact([
                TreeDocOp::InsertText {
                    paragraph_id: wp,
                    offset: 2,
                    text: "X".to_owned(),
                },
                TreeDocOp::DeleteText {
                    paragraph_id: wp,
                    start: 5,
                    end: 6,
                },
            ])
            .expect("edit inside unlocked w:sdt + w:dir");
        let wp_elem = find_element_in_part(wrap_store.package().main_part(), wp).unwrap();
        assert_eq!(project_final_paragraph_text(wp_elem), "NaXmeir");

        wrap_store
            .transact([TreeDocOp::SplitParagraph {
                paragraph_id: wp,
                offset: 2,
                tail_style_id: None,
            }])
            .expect("split inside unlocked inline w:sdt succeeds");
        assert_eq!(wrap_store.index().paragraphs().len(), 2);
        let head = find_element_in_part(
            wrap_store.package().main_part(),
            wrap_store.index().paragraphs()[0],
        )
        .unwrap();
        let tail = find_element_in_part(
            wrap_store.package().main_part(),
            wrap_store.index().paragraphs()[1],
        )
        .unwrap();
        assert_eq!(project_final_paragraph_text(head), "Na");
        assert_eq!(project_final_paragraph_text(tail), "Xmeir");
    }

    #[test]
    fn rejects_raw_newlines_in_text_and_sdt_wrapped_cell_final_block_delete() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc>
                    <w:sdt><w:sdtPr><w:text/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>OnlyInCell</w:t></w:r></w:p></w:sdtContent></w:sdt>
                </w:tc></w:tr></w:tbl>
                <w:p><w:r><w:t>Body</w:t></w:r></w:p>
            </w:body></w:document>"#
        );
        let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
        let cell_sdt_p = store.index().paragraphs()[0];
        let body_p = store.index().paragraphs()[1];
        let body_id = store.package().main_part().root.children[0]
            .as_element()
            .unwrap()
            .id;

        // Raw CR/LF rejected in InsertText and ReplaceStoryBlocks.
        assert!(matches!(
            store.transact([TreeDocOp::InsertText {
                paragraph_id: body_p,
                offset: 0,
                text: "a\nb".to_owned(),
            }]),
            Err(StoreRejection::InvalidArgs(_))
        ));
        assert!(matches!(
            store.transact([TreeDocOp::InsertText {
                paragraph_id: body_p,
                offset: 0,
                text: "a\rb".to_owned(),
            }]),
            Err(StoreRejection::InvalidArgs(_))
        ));
        assert!(matches!(
            store.transact([TreeDocOp::ReplaceStoryBlocks {
                story_root_id: body_id,
                paragraphs: vec!["line1\nline2".to_owned()],
            }]),
            Err(StoreRejection::InvalidArgs(_))
        ));

        // DeleteBlock on sole paragraph inside <w:tc><w:sdt><w:sdtContent><w:p/></w:sdtContent></w:sdt></w:tc>
        // must fail with BlockRequired.
        assert_eq!(
            store.transact([TreeDocOp::DeleteBlock {
                block_id: cell_sdt_p,
            }]),
            Err(StoreRejection::BlockRequired)
        );
    }

    #[test]
    fn outline_move_body_block_range_preserves_subtrees_sect_pr_and_undo() {
        use crate::package_edit::validate_package_invariants;

        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>H1 Alpha</w:t></w:r></w:p>
                <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>Table Cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                <w:p><w:bookmarkStart w:id="1" w:name="bm_alpha"/><w:r><w:t>Body Alpha</w:t></w:r><w:bookmarkEnd w:id="1"/></w:p>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>H1 Beta</w:t></w:r></w:p>
                <w:p><w:r><w:t>Body Beta</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
            </w:body></w:document>"#
        );
        let initial_pkg = pkg_from_doc_xml(&doc);
        let mut store = TreeDocumentStore::new(initial_pkg.clone());

        // Move [3..5) ("H1 Beta", "Body Beta") up to 0.
        store
            .transact([TreeDocOp::MoveBodyBlockRange {
                start_index: 3,
                end_index: 5,
                target_index: 0,
            }])
            .expect("move subtree up");
        validate_package_invariants(store.package()).expect("invariants hold after move up");

        let body = store.package().main_part().root.children[0]
            .as_element()
            .expect("body");
        assert_eq!(body.children.len(), 6);
        assert!(
            body.children[5]
                .as_element()
                .is_some_and(|e| e.is_wml("sectPr"))
        );
        assert_eq!(
            project_final_paragraph_text(body.children[0].as_element().unwrap()),
            "H1 Beta"
        );
        assert_eq!(
            project_final_paragraph_text(body.children[1].as_element().unwrap()),
            "Body Beta"
        );
        assert_eq!(
            project_final_paragraph_text(body.children[2].as_element().unwrap()),
            "H1 Alpha"
        );
        assert_eq!(body.children[3].kind(), Some(NodeKind::Table));
        assert_eq!(
            project_final_paragraph_text(body.children[4].as_element().unwrap()),
            "Body Alpha"
        );
        assert!(store.index().bookmark("bm_alpha").is_some());

        // Reject invalid bounds, inverted range, inside-range target, and crossing sectPr.
        assert!(
            store
                .transact([TreeDocOp::MoveBodyBlockRange {
                    start_index: 2,
                    end_index: 2,
                    target_index: 0,
                }])
                .is_err()
        );
        assert!(
            store
                .transact([TreeDocOp::MoveBodyBlockRange {
                    start_index: 0,
                    end_index: 3,
                    target_index: 1,
                }])
                .is_err()
        );
        assert!(
            store
                .transact([TreeDocOp::MoveBodyBlockRange {
                    start_index: 4,
                    end_index: 6,
                    target_index: 0,
                }])
                .is_err()
        );
        assert!(
            store
                .transact([TreeDocOp::MoveBodyBlockRange {
                    start_index: 0,
                    end_index: 2,
                    target_index: 6,
                }])
                .is_err()
        );

        // Move [0..2) back down to 5 (right before sectPr) and verify undo/redo.
        store
            .transact([TreeDocOp::MoveBodyBlockRange {
                start_index: 0,
                end_index: 2,
                target_index: 5,
            }])
            .expect("move subtree down before sectPr");
        let body_after_down = store.package().main_part().root.children[0]
            .as_element()
            .unwrap();
        assert_eq!(
            project_final_paragraph_text(body_after_down.children[0].as_element().unwrap()),
            "H1 Alpha"
        );
        assert_eq!(
            project_final_paragraph_text(body_after_down.children[3].as_element().unwrap()),
            "H1 Beta"
        );

        assert!(store.undo().is_some());
        assert!(store.undo().is_some());
        assert_eq!(store.package(), &initial_pkg);
        assert!(store.redo().is_some());
        assert!(store.redo().is_some());

        // No-op moves (target == start or target == end) succeed without pushing redundant undo.
        let rev_before_noop = store.revision();
        let noop_res = store
            .transact([TreeDocOp::MoveBodyBlockRange {
                start_index: 0,
                end_index: 2,
                target_index: 0,
            }])
            .expect("no-op move");
        assert_eq!(noop_res.from_revision, rev_before_noop);
        assert_eq!(noop_res.to_revision, rev_before_noop);

        // Moving on a body without trailing sectPr works cleanly up to children.len().
        let no_sect_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>One</w:t></w:r></w:p>
                <w:sdt><w:sdtPr><w:text/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>Two</w:t></w:r></w:p></w:sdtContent></w:sdt>
                <w:p><w:r><w:t>Three</w:t></w:r></w:p>
            </w:body></w:document>"#
        );
        let mut no_sect_store = TreeDocumentStore::new(pkg_from_doc_xml(&no_sect_doc));
        no_sect_store
            .transact([TreeDocOp::MoveBodyBlockRange {
                start_index: 0,
                end_index: 2,
                target_index: 3,
            }])
            .expect("move including SDT without sectPr");
        let ns_body = no_sect_store.package().main_part().root.children[0]
            .as_element()
            .unwrap();
        assert_eq!(
            project_final_paragraph_text(ns_body.children[0].as_element().unwrap()),
            "Three"
        );
        assert_eq!(ns_body.children[1].kind(), Some(NodeKind::Paragraph));
        assert_eq!(ns_body.children[2].kind(), Some(NodeKind::ContentControl));
    }
}
