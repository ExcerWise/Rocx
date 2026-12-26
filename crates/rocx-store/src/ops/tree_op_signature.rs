use super::{
    AppliedOpSummary, Arc, ElementMeta, HashSet, MAX_GUARD_DEPTH, NamespaceBinding, NodeId,
    NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, OoxmlText, PartId,
    PartIndex, SdtLockState, StoreRejection, TreeDocOp, XmlNamespace, chart, comments, drawing,
    fields, formatting, is_valid_xml_text, is_xml_ncname, links, media_ole, review, sdt, section,
    table, text,
};

/// Executes one `TreeDocOp` against `pkg` and `target_part`.
pub(crate) fn apply_tree_op_with_signature_provider(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    op: &TreeDocOp,
    alloc: &mut NodeIdAllocator,
    signature_provider: Option<&dyn rocx_contracts::OoxmlSignatureProvider>,
) -> Result<AppliedOpSummary, StoreRejection> {
    match op {
        TreeDocOp::InsertText { .. }
        | TreeDocOp::DeleteText { .. }
        | TreeDocOp::InsertTab { .. }
        | TreeDocOp::InsertHardBreak { .. }
        | TreeDocOp::InsertPageBreak { .. }
        | TreeDocOp::SplitParagraph { .. }
        | TreeDocOp::JoinParagraphs { .. }
        | TreeDocOp::DeleteBlock { .. }
        | TreeDocOp::MoveBodyBlockRange { .. }
        | TreeDocOp::ReplaceStoryBlocks { .. } => {
            text::apply_text_op(pkg, index, target_part, op, alloc)
        }
        TreeDocOp::SetRunProperties { .. }
        | TreeDocOp::SetRunLanguage { .. }
        | TreeDocOp::SetDocumentLanguage { .. }
        | TreeDocOp::SetRunTypography { .. }
        | TreeDocOp::SetEmphasisMark { .. }
        | TreeDocOp::InsertRuby { .. }
        | TreeDocOp::UpdateRuby { .. }
        | TreeDocOp::RemoveRuby { .. }
        | TreeDocOp::SetParagraphProperties { .. }
        | TreeDocOp::SetParagraphMarkProperties { .. }
        | TreeDocOp::ClearParagraphMarkTypography { .. }
        | TreeDocOp::SetParagraphTabStops { .. }
        | TreeDocOp::SetParagraphBorders { .. }
        | TreeDocOp::SetDropCap { .. }
        | TreeDocOp::SetListLevel { .. }
        | TreeDocOp::SetListNumbering { .. } => {
            formatting::apply_formatting_op(pkg, index, target_part, op, alloc)
        }
        TreeDocOp::SetSectionProperties { .. }
        | TreeDocOp::SetSectionExtendedProperties { .. }
        | TreeDocOp::SetSectionPageSetup(_)
        | TreeDocOp::SetSectionLineNumbering { .. }
        | TreeDocOp::SetSectionMark { .. }
        | TreeDocOp::SetSectionPageNumberStart { .. } => {
            section::apply_section_op(pkg, index, target_part, op, alloc)
        }
        TreeDocOp::InsertTable { .. }
        | TreeDocOp::InsertTableRow { .. }
        | TreeDocOp::DeleteTableRow { .. }
        | TreeDocOp::InsertTableColumn { .. }
        | TreeDocOp::DeleteTableColumn { .. }
        | TreeDocOp::MergeTableCells { .. }
        | TreeDocOp::SplitTableCell { .. }
        | TreeDocOp::SetTableColumnWidths { .. }
        | TreeDocOp::SetTableRowHeight { .. }
        | TreeDocOp::SetTableProperties { .. }
        | TreeDocOp::SetTableCellBorders { .. }
        | TreeDocOp::SetTableCellFill { .. }
        | TreeDocOp::SetTableCellVerticalAlignment { .. }
        | TreeDocOp::SetTableLookAndOptions { .. }
        | TreeDocOp::SetTableBidiVisual { .. }
        | TreeDocOp::SetTableRowProperties { .. }
        | TreeDocOp::SetTableColumnProperties { .. }
        | TreeDocOp::SetTableCellProperties { .. }
        | TreeDocOp::SortTableRows { .. }
        | TreeDocOp::ConvertTextToTable { .. }
        | TreeDocOp::ConvertTableToText { .. } => {
            table::apply_table_op(pkg, index, target_part, op, alloc)
        }
        TreeDocOp::InsertHyperlink { .. }
        | TreeDocOp::SetHyperlinkTarget { .. }
        | TreeDocOp::RemoveHyperlink { .. }
        | TreeDocOp::InsertBookmark { .. }
        | TreeDocOp::DeleteBookmark { .. } => {
            links::apply_link_op(pkg, index, target_part, op, alloc)
        }
        TreeDocOp::InsertPageField { .. }
        | TreeDocOp::InsertComplexField { .. }
        | TreeDocOp::SetFieldResult { .. }
        | TreeDocOp::RefreshFieldResults { .. }
        | TreeDocOp::SetTableCellFormula { .. }
        | TreeDocOp::RefreshTableFormulas { .. }
        | TreeDocOp::InsertToc { .. }
        | TreeDocOp::InsertCaption { .. }
        | TreeDocOp::InsertTableOfFigures { .. }
        | TreeDocOp::ReplaceTocResult { .. }
        | TreeDocOp::RemoveToc { .. }
        | TreeDocOp::RewriteTocPageNumbers { .. }
        | TreeDocOp::InsertTcEntry { .. }
        | TreeDocOp::InsertXeEntry { .. }
        | TreeDocOp::InsertIndex { .. }
        | TreeDocOp::ReplaceIndexResult { .. }
        | TreeDocOp::RemoveIndex { .. }
        | TreeDocOp::InsertCitation { .. }
        | TreeDocOp::InsertBibliography { .. }
        | TreeDocOp::ReplaceBibliographyResult { .. }
        | TreeDocOp::InsertEquation { .. }
        | TreeDocOp::UpdateEquation { .. }
        | TreeDocOp::RemoveEquation { .. }
        | TreeDocOp::SetLegacyCheckbox { .. }
        | TreeDocOp::SetLegacyDropdown { .. }
        | TreeDocOp::SetTextFormFieldDefault { .. }
        | TreeDocOp::InsertLegacyFormField { .. }
        | TreeDocOp::SetDocVariable { .. }
        | TreeDocOp::InsertZoteroCitation { .. }
        | TreeDocOp::UpdateZoteroCitation { .. }
        | TreeDocOp::InsertZoteroBibliography { .. }
        | TreeDocOp::ReplaceZoteroBibliography { .. }
        | TreeDocOp::UnlinkZoteroFields => {
            fields::apply_field_op(pkg, index, target_part, op, alloc)
        }
        TreeDocOp::InsertContentControl { .. }
        | TreeDocOp::SetContentControlValue { .. }
        | TreeDocOp::SetContentControlProperties { .. }
        | TreeDocOp::RemoveContentControl { .. }
        | TreeDocOp::InsertRepeatingSectionItem { .. }
        | TreeDocOp::DuplicateRepeatingSectionItem { .. }
        | TreeDocOp::RemoveRepeatingSectionItem { .. }
        | TreeDocOp::ReorderRepeatingSectionItem { .. } => {
            sdt::apply_sdt_op_inner(pkg, index, target_part, op, alloc, signature_provider)
        }
        TreeDocOp::InsertDrawing { .. }
        | TreeDocOp::ReplaceDrawingResource { .. }
        | TreeDocOp::DeleteDrawing { .. }
        | TreeDocOp::ResizeDrawing { .. }
        | TreeDocOp::CropDrawing { .. }
        | TreeDocOp::PositionDrawing { .. }
        | TreeDocOp::SetDrawingWrap { .. }
        | TreeDocOp::SetDrawingMetadata { .. }
        | TreeDocOp::TransformDrawing { .. }
        | TreeDocOp::SetDrawingOpacity { .. }
        | TreeDocOp::SetDrawingBehindDoc { .. }
        | TreeDocOp::SetDrawingEffects { .. }
        | TreeDocOp::CompressDrawingImages { .. }
        | TreeDocOp::InsertShape { .. }
        | TreeDocOp::UpdateShapeStyle { .. }
        | TreeDocOp::LinkTextBoxes { .. }
        | TreeDocOp::UnlinkTextBox { .. }
        | TreeDocOp::InsertSmartArt { .. }
        | TreeDocOp::UpdateSmartArt { .. }
        | TreeDocOp::InsertBarcode { .. }
        | TreeDocOp::UpdateBarcode { .. } => {
            drawing::apply_drawing_op(pkg, index, target_part, op, alloc)
        }
        TreeDocOp::UpdateChartSeries { .. }
        | TreeDocOp::SetChartTitle { .. }
        | TreeDocOp::SetChartType { .. }
        | TreeDocOp::SetChartLegend { .. }
        | TreeDocOp::SetChartAxisBounds { .. } => {
            chart::apply_chart_op(pkg, index, target_part, op)
        }
        TreeDocOp::InsertOleObject {
            paragraph_id,
            offset,
            filename,
            bytes,
            prog_id,
            display_as_icon,
        } => media_ole::apply_insert_ole_object(
            pkg,
            index,
            target_part,
            media_ole::OleInsertArgs {
                paragraph_id: *paragraph_id,
                offset: *offset,
                filename,
                bytes,
                prog_id: prog_id.as_deref(),
                display_as_icon: *display_as_icon,
            },
            alloc,
        ),
        TreeDocOp::InsertEmbeddedMedia {
            paragraph_id,
            offset,
            spec,
        } => media_ole::apply_insert_embedded_media(
            pkg,
            index,
            target_part,
            *paragraph_id,
            *offset,
            spec,
            alloc,
        ),
        TreeDocOp::UpdateEmbeddedObject { node_id, spec } => {
            media_ole::apply_update_embedded_object(pkg, index, target_part, *node_id, spec, alloc)
        }
        TreeDocOp::DeleteEmbeddedObject { node_id } => {
            media_ole::apply_delete_embedded_object(pkg, index, target_part, *node_id)
        }
        TreeDocOp::SetTrackRevisions { .. }
        | TreeDocOp::InsertTrackedText { .. }
        | TreeDocOp::DeleteTrackedRange { .. }
        | TreeDocOp::SplitParagraphTracked { .. }
        | TreeDocOp::JoinParagraphsTracked { .. }
        | TreeDocOp::SetRunPropertiesTracked { .. }
        | TreeDocOp::SetParagraphPropertiesTracked { .. }
        | TreeDocOp::MoveTrackedRange { .. }
        | TreeDocOp::InsertTableRowTracked { .. }
        | TreeDocOp::DeleteTableRowTracked { .. }
        | TreeDocOp::InsertTableCellTracked { .. }
        | TreeDocOp::DeleteTableCellTracked { .. }
        | TreeDocOp::MergeTableCellsTracked { .. }
        | TreeDocOp::SetTablePropertiesTracked { .. }
        | TreeDocOp::SetTableRowPropertiesTracked { .. }
        | TreeDocOp::SetTableCellPropertiesTracked { .. }
        | TreeDocOp::SetTableColumnWidthsTracked { .. }
        | TreeDocOp::AcceptRevisionIds { .. }
        | TreeDocOp::RejectRevisionIds { .. } => {
            review::apply_review_op(pkg, index, target_part, op, alloc)
        }
        TreeDocOp::CreateComment { .. }
        | TreeDocOp::ReplyToComment { .. }
        | TreeDocOp::EditCommentText { .. }
        | TreeDocOp::SetCommentDone { .. }
        | TreeDocOp::DeleteCommentThread { .. }
        | TreeDocOp::CreateRichComment { .. }
        | TreeDocOp::ReplyToRichComment { .. }
        | TreeDocOp::EditRichComment { .. }
        | TreeDocOp::SetCommentTask { .. }
        | TreeDocOp::AddCommentReaction { .. }
        | TreeDocOp::RemoveCommentReaction { .. } => {
            comments::apply_comment_op(pkg, index, target_part, op, alloc)
        }
    }
}

/// Finds an element node by [`NodeId`] in `part`.
#[must_use]
pub fn find_element_in_part(part: &OoxmlPart, id: NodeId) -> Option<&OoxmlElement> {
    fn walk(elem: &OoxmlElement, id: NodeId) -> Option<&OoxmlElement> {
        if elem.id == id {
            return Some(elem);
        }
        for child in &elem.children {
            if let OoxmlNode::Element(ce) = child
                && let Some(found) = walk(ce, id)
            {
                return Some(found);
            }
        }
        None
    }
    walk(&part.root, id)
}

/// Looks up an element by `id` using `index` path navigation in O(depth).
#[must_use]
pub fn find_element_indexed<'a>(
    part: &'a OoxmlPart,
    index: &PartIndex,
    id: NodeId,
) -> Option<&'a Arc<OoxmlElement>> {
    let path = path_from_root(index, id)?;
    let mut node = &part.root;
    for idx in path {
        node = node.children.get(idx)?.as_element()?;
    }
    Some(node)
}

pub(crate) fn path_from_root(index: &PartIndex, id: NodeId) -> Option<Vec<usize>> {
    let mut reversed = Vec::new();
    let mut cur = id;
    let mut steps = 0usize;
    while let Some(loc) = index.location(cur) {
        steps += 1;
        if steps > 1024 {
            return None;
        }
        let Some(parent) = loc.parent else {
            reversed.reverse();
            return Some(reversed);
        };
        reversed.push(loc.child_index);
        cur = parent;
    }
    None
}

/// Replaces the `Arc<OoxmlElement>` at `target_id` along its ancestor path, returning a new `OoxmlPart`.
pub(crate) fn replace_element_in_part(
    part: &OoxmlPart,
    index: &PartIndex,
    target_id: NodeId,
    replacement: Arc<OoxmlElement>,
) -> Result<OoxmlPart, StoreRejection> {
    let path = path_from_root(index, target_id).ok_or(StoreRejection::NodeNotFound)?;
    let new_root = replace_at_path(&part.root, &path, replacement)?;
    Ok(OoxmlPart {
        part_id: part.part_id.clone(),
        content_type: part.content_type.clone(),
        root: new_root,
    })
}

pub(super) fn replace_at_path(
    node: &Arc<OoxmlElement>,
    path: &[usize],
    replacement: Arc<OoxmlElement>,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    let Some((&first, rest)) = path.split_first() else {
        return Ok(replacement);
    };
    let child_elem = node
        .children
        .get(first)
        .and_then(OoxmlNode::as_element)
        .ok_or(StoreRejection::NodeNotFound)?;
    let updated_child = replace_at_path(child_elem, rest, replacement)?;
    let mut next_children = node.children.to_vec();
    next_children[first] = OoxmlNode::Element(updated_child);
    Ok(node.with_children(next_children))
}

/// Updates the `parts` map of `pkg` with an edited `OoxmlPart` and refreshes `index`.
pub(crate) fn commit_part_to_package(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    updated: OoxmlPart,
) {
    *index = PartIndex::build(&updated);
    Arc::make_mut(&mut pkg.parts).insert(updated.part_id.clone(), updated);
}

/// Deep-clones an element subtree while allocating fresh unique `NodeId`s for every node.
#[must_use]
pub(crate) fn clone_subtree_fresh_ids(
    elem: &OoxmlElement,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let children = elem
        .children
        .iter()
        .map(|c| match c {
            OoxmlNode::Element(ce) => OoxmlNode::Element(clone_subtree_fresh_ids(ce, alloc)),
            OoxmlNode::Text(t) => OoxmlNode::Text(Arc::new(OoxmlText {
                id: alloc.alloc(),
                value: t.value.clone(),
            })),
        })
        .collect::<Vec<_>>();
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: elem.kind,
        prefix_tag: elem.prefix_tag,
        namespace: elem.namespace.clone(),
        local_name: Arc::clone(&elem.local_name),
        meta: elem.meta.clone(),
        attributes: elem.attributes.clone(),
        children: children.into_boxed_slice(),
    })
}

/// Collects every `NodeId` inside `elem`'s subtree.
pub(crate) fn collect_subtree_ids(elem: &OoxmlElement, out: &mut Vec<NodeId>) {
    out.push(elem.id);
    for child in &elem.children {
        match child {
            OoxmlNode::Element(ce) => collect_subtree_ids(ce, out),
            OoxmlNode::Text(t) => out.push(t.id),
        }
    }
}

/// Returns `true` if `elem` is a `w:pPr` element.
#[must_use]
pub(crate) fn is_ppr(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::ParagraphProperties
        || (elem.kind == NodeKind::Generic && elem.is_wml("pPr"))
}

/// Returns `true` if `elem` is a `w:rPr` element.
#[must_use]
pub(crate) fn is_rpr(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::RunProperties || (elem.kind == NodeKind::Generic && elem.is_wml("rPr"))
}

/// Returns the index and reference of `w:pPr` child inside `paragraph`, if present.
#[must_use]
pub(crate) fn find_ppr(paragraph: &OoxmlElement) -> Option<(usize, &Arc<OoxmlElement>)> {
    paragraph
        .children
        .iter()
        .enumerate()
        .find_map(|(i, c)| c.as_element().filter(|e| is_ppr(e)).map(|e| (i, e)))
}

/// Returns the index and reference of `w:rPr` child inside `parent`, if present.
#[must_use]
pub(crate) fn find_rpr(parent: &OoxmlElement) -> Option<(usize, &Arc<OoxmlElement>)> {
    parent
        .children
        .iter()
        .enumerate()
        .find_map(|(i, c)| c.as_element().filter(|e| is_rpr(e)).map(|e| (i, e)))
}

/// Returns a cloned `w:pPr` element without any direct `w:sectPr` child, or `None` if empty.
#[must_use]
pub(crate) fn clone_ppr_without_sect_pr(
    ppr: &OoxmlElement,
    alloc: &mut NodeIdAllocator,
) -> Option<Arc<OoxmlElement>> {
    let kept: Vec<OoxmlNode> = ppr
        .children
        .iter()
        .filter_map(|c| {
            let elem = c.as_element()?;
            if elem.is_wml("sectPr") {
                None
            } else {
                Some(OoxmlNode::Element(clone_subtree_fresh_ids(elem, alloc)))
            }
        })
        .collect();
    if kept.is_empty() {
        return None;
    }
    Some(Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::ParagraphProperties,
        prefix_tag: ppr.prefix_tag,
        namespace: ppr.namespace.clone(),
        local_name: Arc::clone(&ppr.local_name),
        meta: ppr.meta.clone(),
        attributes: ppr.attributes.clone(),
        children: kept.into_boxed_slice(),
    }))
}

/// Returns `true` when any child or descendant of `elem` is a content or property revision node.
pub(crate) fn subtree_has_revision_markup(elem: &OoxmlElement) -> bool {
    fn walk(elem: &OoxmlElement, depth: usize) -> bool {
        if depth > MAX_GUARD_DEPTH {
            return false;
        }
        if elem.kind.is_content_revision_kind()
            || matches!(
                elem.kind,
                NodeKind::DeletedText
                    | NodeKind::MoveFromRangeStart
                    | NodeKind::MoveFromRangeEnd
                    | NodeKind::MoveToRangeStart
                    | NodeKind::MoveToRangeEnd
            )
        {
            return true;
        }
        if elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "ins"
                    | "del"
                    | "moveFrom"
                    | "moveTo"
                    | "delText"
                    | "delInstrText"
                    | "pPrChange"
                    | "rPrChange"
                    | "tblPrChange"
                    | "tblPrExChange"
                    | "trPrChange"
                    | "tcPrChange"
                    | "sectPrChange"
                    | "tblGridChange"
                    | "cellIns"
                    | "cellDel"
                    | "cellMerge"
                    | "numberingChange"
                    | "customXmlInsRangeStart"
                    | "customXmlInsRangeEnd"
                    | "customXmlDelRangeStart"
                    | "customXmlDelRangeEnd"
                    | "customXmlMoveFromRangeStart"
                    | "customXmlMoveFromRangeEnd"
                    | "customXmlMoveToRangeStart"
                    | "customXmlMoveToRangeEnd"
            )
        {
            return true;
        }
        elem.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|ce| walk(ce, depth + 1))
    }
    walk(elem, 0)
}

/// Returns `true` when `paragraph`'s `w:pPr` contains revision markup (`pPrChange` or `rPr/ins|del`).
pub(crate) fn ppr_has_revision_markup(paragraph: &OoxmlElement) -> bool {
    find_ppr(paragraph).is_some_and(|(_, ppr)| subtree_has_revision_markup(ppr))
}

pub(crate) fn sdt_own_lock_state(sdt: &OoxmlElement) -> SdtLockState {
    let mut state = SdtLockState {
        wrapper_locked: false,
        content_locked: false,
        data_bound: false,
    };
    let Some(pr) = sdt
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| {
            e.kind == NodeKind::ContentControlProperties
                || (e.kind == NodeKind::Generic && e.is_wml("sdtPr"))
        })
    else {
        return state;
    };
    for child in &pr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.kind == NodeKind::ContentControlDataBinding || ce.is_wml("dataBinding") {
            state.data_bound = true;
        }
        if ce.is_wml("lock")
            && let Some(val) = ce.wml_attr("val")
        {
            match val {
                "sdtLocked" => state.wrapper_locked = true,
                "contentLocked" => state.content_locked = true,
                "sdtContentLocked" => {
                    state.wrapper_locked = true;
                    state.content_locked = true;
                }
                _ => {}
            }
        }
    }
    state
}

/// Checks ancestor content controls from `target_id` up to root.
pub(crate) fn ancestor_sdt_lock(
    part: &OoxmlPart,
    index: &PartIndex,
    target_id: NodeId,
) -> SdtLockState {
    let mut combined = SdtLockState {
        wrapper_locked: false,
        content_locked: false,
        data_bound: false,
    };
    let mut cur = index.parent_of(target_id);
    let mut steps = 0usize;
    while let Some(pid) = cur {
        steps += 1;
        if steps > 1024 {
            break;
        }
        if let Some(elem) = find_element_indexed(part, index, pid)
            && (elem.kind == NodeKind::ContentControl || elem.is_wml("sdt"))
        {
            let lock = sdt_own_lock_state(elem);
            combined.wrapper_locked |= lock.wrapper_locked;
            combined.content_locked |= lock.content_locked;
            if !sdt::sdt_has_w15_kind(elem, "repeatingSection") {
                combined.data_bound |= lock.data_bound;
            }
        }
        cur = index.parent_of(pid);
    }
    combined
}

/// Checks if deleting/replacing a subtree would touch a locked or bound `w:sdt`.
pub(crate) fn subtree_has_locked_sdt(elem: &OoxmlElement) -> bool {
    fn walk(elem: &OoxmlElement, depth: usize) -> bool {
        if depth > MAX_GUARD_DEPTH {
            return false;
        }
        if elem.kind == NodeKind::ContentControl || elem.is_wml("sdt") {
            let lock = sdt_own_lock_state(elem);
            if lock.wrapper_locked || lock.content_locked || lock.data_bound {
                return true;
            }
        }
        elem.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|ce| walk(ce, depth + 1))
    }
    walk(elem, 0)
}

/// Ensures `val` is non-empty valid XML text (rejects empty or control chars).
pub(crate) fn validate_non_empty_xml(label: &str, value: &str) -> Result<(), StoreRejection> {
    if value.is_empty() || !is_valid_xml_text(value) {
        return Err(StoreRejection::InvalidArgs(format!(
            "{label} must be non-empty valid XML text"
        )));
    }
    Ok(())
}

/// Ensures `name` is a valid XML NCName (`is_xml_ncname`).
pub(crate) fn validate_ncname(label: &str, name: &str) -> Result<(), StoreRejection> {
    if !is_xml_ncname(name) {
        return Err(StoreRejection::InvalidArgs(format!(
            "{label} `{name}` is not a valid XML NCName"
        )));
    }
    Ok(())
}

/// Returns `true` when any ancestor of `node_id` is a content revision element.
pub(crate) fn has_revision_ancestor(part: &OoxmlPart, index: &PartIndex, node_id: NodeId) -> bool {
    let mut cur = index.parent_of(node_id);
    let mut steps = 0usize;
    while let Some(pid) = cur {
        steps += 1;
        if steps > 1024 {
            break;
        }
        if let Some(elem) = find_element_indexed(part, index, pid)
            && (elem.kind.is_content_revision_kind()
                || (elem.namespace == XmlNamespace::Wml
                    && matches!(
                        elem.local_name.as_ref(),
                        "ins" | "del" | "moveFrom" | "moveTo"
                    )))
        {
            return true;
        }
        cur = index.parent_of(pid);
    }
    false
}

/// Recursively drops any descendant element whose `NodeId` is in `doomed`.
pub(crate) fn remove_nodes_by_id(
    elem: &Arc<OoxmlElement>,
    doomed: &HashSet<NodeId>,
) -> Arc<OoxmlElement> {
    let mut changed = false;
    let mut next_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        match child {
            OoxmlNode::Text(_) => next_children.push(child.clone()),
            OoxmlNode::Element(ce) => {
                if doomed.contains(&ce.id) {
                    changed = true;
                    continue;
                }
                let updated = remove_nodes_by_id(ce, doomed);
                if !Arc::ptr_eq(&updated, ce) {
                    changed = true;
                }
                next_children.push(OoxmlNode::Element(updated));
            }
        }
    }
    if changed {
        elem.with_children(next_children)
    } else {
        Arc::clone(elem)
    }
}

/// Attaches missing `(prefix, ns)` namespace declarations on `elem` when absent from `part.root`.
pub(crate) fn ensure_ns_bindings_if_absent(
    part: &OoxmlPart,
    elem: Arc<OoxmlElement>,
    required: &[(&str, XmlNamespace)],
) -> Arc<OoxmlElement> {
    let root_bindings = part.root.namespace_bindings();
    let mut bindings = elem.namespace_bindings().to_vec();
    let mut changed = false;
    for (prefix, ns) in required {
        let on_root = root_bindings
            .iter()
            .any(|b| b.prefix == *prefix && b.namespace == *ns);
        let on_elem = bindings
            .iter()
            .any(|b| b.prefix == *prefix && b.namespace == *ns);
        if !on_root && !on_elem {
            bindings.push(NamespaceBinding {
                prefix: (*prefix).to_owned(),
                namespace: ns.clone(),
            });
            changed = true;
        }
    }
    if !changed {
        return elem;
    }
    let custom_prefix = elem.meta.as_deref().and_then(|m| m.custom_prefix.clone());
    Arc::new(OoxmlElement {
        id: elem.id,
        kind: elem.kind,
        prefix_tag: elem.prefix_tag,
        namespace: elem.namespace.clone(),
        local_name: Arc::clone(&elem.local_name),
        meta: ElementMeta::from_parts(custom_prefix, Arc::from(bindings)),
        attributes: elem.attributes.clone(),
        children: elem.children.clone(),
    })
}
