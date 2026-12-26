use super::{
    CompressedImageTarget, DocumentProtection, DocumentProtectionEdit, NodeId, OoxmlPackage,
    PartId, PartIndex, StoreError, StoreRejection, TreeDocOp, governing_section_for_paragraph,
    read_document_protection, read_tracking_settings, validate_package_invariants, validate_part,
    validate_part_delta,
};

pub(super) fn map_store_err_to_rejection(err: StoreError) -> StoreRejection {
    match err {
        StoreError::TreeInvariant { code, .. } => StoreRejection::TreeInvariant(code),
        StoreError::PackageInvariant { code, .. } => StoreRejection::PackageInvariant(code),
        other => StoreRejection::InvalidOperation(other.to_string()),
    }
}

pub(crate) fn validate_staged_package(
    prev_pkg: &OoxmlPackage,
    next_pkg: &OoxmlPackage,
    touched_parts: &[PartId],
) -> Result<(), StoreRejection> {
    for part_id in touched_parts {
        let Some(next_part) = next_pkg.part(part_id) else {
            continue;
        };
        let res = match prev_pkg.part(part_id) {
            Some(prev_part) => validate_part_delta(prev_part, next_part),
            None => validate_part(next_part),
        };
        res.map_err(map_store_err_to_rejection)?;
    }
    validate_package_invariants(next_pkg).map_err(map_store_err_to_rejection)
}

/// Returns `true` when `op` is permitted under `<w:documentProtection w:edit="forms"/>`.
#[must_use]
pub(crate) const fn is_forms_exempt_op(op: &TreeDocOp) -> bool {
    matches!(
        op,
        TreeDocOp::SetContentControlValue { .. }
            | TreeDocOp::SetLegacyCheckbox { .. }
            | TreeDocOp::SetLegacyDropdown { .. }
            | TreeDocOp::SetTextFormFieldDefault { .. }
    )
}

pub(super) fn owning_paragraph_id(index: &PartIndex, mut node_id: NodeId) -> NodeId {
    for _ in 0..1024 {
        if index.paragraph_ordinal(node_id).is_some() {
            return node_id;
        }
        let Some(parent) = index.parent_of(node_id) else {
            break;
        };
        node_id = parent;
    }
    node_id
}

pub(super) fn op_target_paragraph_id(index: &PartIndex, op: &TreeDocOp) -> Option<NodeId> {
    match op {
        TreeDocOp::InsertText { paragraph_id, .. }
        | TreeDocOp::DeleteText { paragraph_id, .. }
        | TreeDocOp::InsertTab { paragraph_id, .. }
        | TreeDocOp::InsertHardBreak { paragraph_id, .. }
        | TreeDocOp::InsertPageBreak { paragraph_id, .. }
        | TreeDocOp::SplitParagraph { paragraph_id, .. }
        | TreeDocOp::SetRunProperties { paragraph_id, .. }
        | TreeDocOp::SetRunLanguage { paragraph_id, .. }
        | TreeDocOp::SetRunTypography { paragraph_id, .. }
        | TreeDocOp::SetEmphasisMark { paragraph_id, .. }
        | TreeDocOp::InsertRuby { paragraph_id, .. }
        | TreeDocOp::UpdateRuby { paragraph_id, .. }
        | TreeDocOp::RemoveRuby { paragraph_id, .. }
        | TreeDocOp::SetParagraphProperties { paragraph_id, .. }
        | TreeDocOp::SetParagraphMarkProperties { paragraph_id, .. }
        | TreeDocOp::ClearParagraphMarkTypography { paragraph_id }
        | TreeDocOp::SetParagraphTabStops { paragraph_id, .. }
        | TreeDocOp::SetParagraphBorders { paragraph_id, .. }
        | TreeDocOp::SetDropCap { paragraph_id, .. }
        | TreeDocOp::SetListLevel { paragraph_id, .. }
        | TreeDocOp::SetListNumbering { paragraph_id, .. }
        | TreeDocOp::SetSectionMark { paragraph_id, .. }
        | TreeDocOp::InsertHyperlink { paragraph_id, .. }
        | TreeDocOp::InsertBookmark { paragraph_id, .. }
        | TreeDocOp::InsertPageField { paragraph_id, .. }
        | TreeDocOp::InsertComplexField { paragraph_id, .. }
        | TreeDocOp::InsertTcEntry { paragraph_id, .. }
        | TreeDocOp::InsertXeEntry { paragraph_id, .. }
        | TreeDocOp::InsertCitation { paragraph_id, .. }
        | TreeDocOp::InsertEquation { paragraph_id, .. }
        | TreeDocOp::InsertDrawing { paragraph_id, .. }
        | TreeDocOp::InsertShape { paragraph_id, .. }
        | TreeDocOp::InsertSmartArt { paragraph_id, .. }
        | TreeDocOp::InsertBarcode { paragraph_id, .. }
        | TreeDocOp::InsertOleObject { paragraph_id, .. }
        | TreeDocOp::InsertEmbeddedMedia { paragraph_id, .. }
        | TreeDocOp::InsertLegacyFormField { paragraph_id, .. }
        | TreeDocOp::InsertZoteroCitation { paragraph_id, .. } => Some(*paragraph_id),
        TreeDocOp::JoinParagraphs { first_id, .. } => Some(*first_id),
        TreeDocOp::DeleteBlock { block_id } => Some(*block_id),
        TreeDocOp::SetSectionProperties {
            anchor_paragraph_id,
            ..
        }
        | TreeDocOp::SetSectionExtendedProperties {
            anchor_paragraph_id,
            ..
        }
        | TreeDocOp::SetSectionLineNumbering {
            anchor_paragraph_id,
            ..
        } => *anchor_paragraph_id,
        TreeDocOp::SetSectionPageSetup(setup) => setup.anchor_paragraph_id,
        TreeDocOp::ReplaceStoryBlocks { story_root_id, .. } => Some(*story_root_id),
        TreeDocOp::InsertTable {
            anchor_block_id, ..
        }
        | TreeDocOp::InsertToc {
            anchor_block_id, ..
        } => Some(*anchor_block_id),
        TreeDocOp::InsertCaption {
            anchor_paragraph_id,
            ..
        } => Some(*anchor_paragraph_id),
        TreeDocOp::InsertTableOfFigures {
            insert_after_paragraph_id,
            ..
        }
        | TreeDocOp::InsertIndex {
            insert_after_paragraph_id,
            ..
        }
        | TreeDocOp::InsertBibliography {
            insert_after_paragraph_id,
            ..
        }
        | TreeDocOp::InsertZoteroBibliography {
            insert_after_paragraph_id,
            ..
        } => *insert_after_paragraph_id,
        TreeDocOp::InsertTableRow { table_id, .. }
        | TreeDocOp::InsertTableColumn { table_id, .. }
        | TreeDocOp::DeleteTableColumn { table_id, .. }
        | TreeDocOp::MergeTableCells { table_id, .. }
        | TreeDocOp::SetTableColumnWidths { table_id, .. }
        | TreeDocOp::SetTableProperties { table_id, .. }
        | TreeDocOp::SetTableLookAndOptions { table_id, .. }
        | TreeDocOp::SetTableBidiVisual { table_id, .. }
        | TreeDocOp::SetTableColumnProperties { table_id, .. }
        | TreeDocOp::SortTableRows { table_id, .. }
        | TreeDocOp::ConvertTableToText { table_id, .. } => Some(*table_id),
        TreeDocOp::ConvertTextToTable { paragraph_ids, .. } => paragraph_ids.first().copied(),
        TreeDocOp::DeleteTableRow { row_id } | TreeDocOp::SetTableRowHeight { row_id, .. } => {
            Some(*row_id)
        }
        TreeDocOp::SetTableRowProperties { row_ids, .. } => row_ids.first().copied(),
        TreeDocOp::SplitTableCell { cell_id, .. } => Some(*cell_id),
        TreeDocOp::SetTableCellBorders { cell_ids, .. }
        | TreeDocOp::SetTableCellFill { cell_ids, .. }
        | TreeDocOp::SetTableCellVerticalAlignment { cell_ids, .. }
        | TreeDocOp::SetTableCellProperties { cell_ids, .. } => cell_ids.first().copied(),
        TreeDocOp::SetHyperlinkTarget { hyperlink_id, .. }
        | TreeDocOp::RemoveHyperlink { hyperlink_id } => Some(*hyperlink_id),
        TreeDocOp::DeleteBookmark { name } => index.bookmark(name),
        TreeDocOp::SetFieldResult { field_start_id, .. } => Some(*field_start_id),
        TreeDocOp::RefreshFieldResults { .. }
        | TreeDocOp::SetDocVariable { .. }
        | TreeDocOp::UnlinkZoteroFields => None,
        TreeDocOp::UpdateZoteroCitation {
            begin_fld_char_id, ..
        }
        | TreeDocOp::ReplaceZoteroBibliography {
            begin_fld_char_id, ..
        } => Some(*begin_fld_char_id),
        TreeDocOp::SetTableCellFormula { cell_id, .. } => Some(*cell_id),
        TreeDocOp::RefreshTableFormulas { table_id } => Some(*table_id),
        TreeDocOp::ReplaceTocResult { toc_id, .. }
        | TreeDocOp::RemoveToc { toc_id }
        | TreeDocOp::RewriteTocPageNumbers { toc_id, .. } => Some(*toc_id),
        TreeDocOp::ReplaceIndexResult { index_id, .. } | TreeDocOp::RemoveIndex { index_id } => {
            Some(*index_id)
        }
        TreeDocOp::ReplaceBibliographyResult {
            bibliography_id, ..
        } => Some(*bibliography_id),
        TreeDocOp::UpdateEquation { equation_id, .. }
        | TreeDocOp::RemoveEquation { equation_id } => {
            Some(owning_paragraph_id(index, *equation_id))
        }
        TreeDocOp::SetLegacyCheckbox { fld_char_id, .. }
        | TreeDocOp::SetLegacyDropdown { fld_char_id, .. }
        | TreeDocOp::SetTextFormFieldDefault { fld_char_id, .. } => Some(*fld_char_id),
        TreeDocOp::InsertContentControl { anchor_id, .. } => Some(*anchor_id),
        TreeDocOp::SetContentControlValue { sdt_id, .. }
        | TreeDocOp::SetContentControlProperties { sdt_id, .. }
        | TreeDocOp::RemoveContentControl { sdt_id, .. } => Some(*sdt_id),
        TreeDocOp::InsertRepeatingSectionItem {
            repeating_section_id,
            ..
        } => Some(*repeating_section_id),
        TreeDocOp::DuplicateRepeatingSectionItem { item_sdt_id, .. }
        | TreeDocOp::RemoveRepeatingSectionItem { item_sdt_id }
        | TreeDocOp::ReorderRepeatingSectionItem { item_sdt_id, .. } => Some(*item_sdt_id),
        TreeDocOp::ReplaceDrawingResource { drawing_id, .. }
        | TreeDocOp::DeleteDrawing { drawing_id }
        | TreeDocOp::ResizeDrawing { drawing_id, .. }
        | TreeDocOp::CropDrawing { drawing_id, .. }
        | TreeDocOp::PositionDrawing { drawing_id, .. }
        | TreeDocOp::SetDrawingWrap { drawing_id, .. }
        | TreeDocOp::SetDrawingMetadata { drawing_id, .. }
        | TreeDocOp::TransformDrawing { drawing_id, .. }
        | TreeDocOp::SetDrawingOpacity { drawing_id, .. }
        | TreeDocOp::SetDrawingBehindDoc { drawing_id, .. }
        | TreeDocOp::SetDrawingEffects { drawing_id, .. }
        | TreeDocOp::UpdateShapeStyle { drawing_id, .. }
        | TreeDocOp::UnlinkTextBox { drawing_id }
        | TreeDocOp::UpdateSmartArt { drawing_id, .. }
        | TreeDocOp::UpdateBarcode { drawing_id, .. }
        | TreeDocOp::UpdateChartSeries { drawing_id, .. }
        | TreeDocOp::SetChartTitle { drawing_id, .. }
        | TreeDocOp::SetChartType { drawing_id, .. }
        | TreeDocOp::SetChartLegend { drawing_id, .. }
        | TreeDocOp::SetChartAxisBounds { drawing_id, .. } => Some(*drawing_id),
        TreeDocOp::DeleteEmbeddedObject { node_id }
        | TreeDocOp::UpdateEmbeddedObject { node_id, .. } => Some(*node_id),
        TreeDocOp::LinkTextBoxes {
            source_drawing_id, ..
        } => Some(*source_drawing_id),
        TreeDocOp::CompressDrawingImages { .. } | TreeDocOp::SetDocumentLanguage { .. } => None,
        TreeDocOp::InsertTrackedText { paragraph_id, .. }
        | TreeDocOp::DeleteTrackedRange { paragraph_id, .. }
        | TreeDocOp::SplitParagraphTracked { paragraph_id, .. }
        | TreeDocOp::SetRunPropertiesTracked { paragraph_id, .. }
        | TreeDocOp::SetParagraphPropertiesTracked { paragraph_id, .. } => Some(*paragraph_id),
        TreeDocOp::MoveTrackedRange {
            source_paragraph_id,
            ..
        } => Some(*source_paragraph_id),
        TreeDocOp::InsertTableRowTracked { table_id, .. }
        | TreeDocOp::MergeTableCellsTracked { table_id, .. }
        | TreeDocOp::SetTablePropertiesTracked { table_id, .. }
        | TreeDocOp::SetTableColumnWidthsTracked { table_id, .. } => Some(*table_id),
        TreeDocOp::DeleteTableRowTracked { row_id, .. }
        | TreeDocOp::InsertTableCellTracked { row_id, .. } => Some(*row_id),
        TreeDocOp::SetTableRowPropertiesTracked { row_ids, .. } => row_ids.first().copied(),
        TreeDocOp::DeleteTableCellTracked { cell_id, .. } => Some(*cell_id),
        TreeDocOp::SetTableCellPropertiesTracked { cell_ids, .. } => cell_ids.first().copied(),
        TreeDocOp::JoinParagraphsTracked {
            first_paragraph_id, ..
        } => Some(*first_paragraph_id),
        TreeDocOp::CreateComment {
            anchor_paragraph_id,
            ..
        }
        | TreeDocOp::CreateRichComment {
            anchor_paragraph_id,
            ..
        } => Some(*anchor_paragraph_id),
        TreeDocOp::MoveBodyBlockRange { .. }
        | TreeDocOp::SetTrackRevisions { .. }
        | TreeDocOp::AcceptRevisionIds { .. }
        | TreeDocOp::RejectRevisionIds { .. }
        | TreeDocOp::ReplyToComment { .. }
        | TreeDocOp::EditCommentText { .. }
        | TreeDocOp::SetCommentDone { .. }
        | TreeDocOp::DeleteCommentThread { .. }
        | TreeDocOp::ReplyToRichComment { .. }
        | TreeDocOp::EditRichComment { .. }
        | TreeDocOp::SetCommentTask { .. }
        | TreeDocOp::AddCommentReaction { .. }
        | TreeDocOp::RemoveCommentReaction { .. }
        | TreeDocOp::SetSectionPageNumberStart { .. } => None,
    }
}

pub(super) fn section_disables_forms_protection(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    index: &PartIndex,
    node_id: NodeId,
) -> bool {
    if part_id != pkg.main_part_id() {
        return false;
    }
    let Some(part) = pkg.part(part_id) else {
        return false;
    };
    let Some(sect) = governing_section_for_paragraph(part, index, node_id) else {
        return false;
    };
    crate::revision_view::read_section_form_protection(&sect) == Some(false)
}

/// Returns `true` when enforced `<w:documentProtection w:edit="forms"/>` protects `paragraph_id`.
#[must_use]
pub fn is_paragraph_forms_protected(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    index: &PartIndex,
    paragraph_id: NodeId,
) -> bool {
    let prot = read_document_protection(pkg);
    if !prot.enforced || prot.edit != DocumentProtectionEdit::Forms {
        return false;
    }
    !section_disables_forms_protection(pkg, part_id, index, paragraph_id)
}

/// Returns `true` when `drawing_id` in `part_id` is editable under document protection, tracking, and SDT locks.
#[must_use]
pub fn is_drawing_editable(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    index: &PartIndex,
    drawing_id: NodeId,
) -> bool {
    let Some(part) = pkg.part(part_id) else {
        return false;
    };
    if read_tracking_settings(pkg).track_revisions {
        return false;
    }
    let prot = read_document_protection(pkg);
    if prot.enforced {
        match prot.edit {
            DocumentProtectionEdit::None => {}
            DocumentProtectionEdit::ReadOnly
            | DocumentProtectionEdit::Comments
            | DocumentProtectionEdit::TrackedChanges => return false,
            DocumentProtectionEdit::Forms => {
                if !section_disables_forms_protection(pkg, part_id, index, drawing_id) {
                    return false;
                }
            }
        }
    }
    crate::ops::require_editable_drawing(part, index, drawing_id).is_ok()
}

pub(super) fn compress_batch_unprotected_for_forms(
    pkg: &OoxmlPackage,
    target_part: &PartId,
    index: &PartIndex,
    targets: &[CompressedImageTarget],
) -> bool {
    if targets.is_empty() {
        return false;
    }
    let main_id = pkg.main_part_id();
    let mut main_idx_owned = None;
    for target in targets {
        let eff_part = target.part_id.as_ref().unwrap_or(target_part);
        if eff_part != main_id {
            return false;
        }
        let eff_index = if eff_part == target_part {
            index
        } else {
            let Some(main_part) = pkg.part(main_id) else {
                return false;
            };
            main_idx_owned.get_or_insert_with(|| PartIndex::build(main_part))
        };
        if !section_disables_forms_protection(pkg, eff_part, eff_index, target.drawing_id) {
            return false;
        }
    }
    true
}

/// Enforces `word/settings.xml` `<w:documentProtection>` rules cleanly before op application.
pub(crate) fn check_document_protection(
    pkg: &OoxmlPackage,
    index: &PartIndex,
    target_part: &PartId,
    protection: DocumentProtection,
    op: &TreeDocOp,
) -> Result<(), StoreRejection> {
    if !protection.enforced || protection.edit == DocumentProtectionEdit::None {
        return Ok(());
    }
    match protection.edit {
        DocumentProtectionEdit::None => Ok(()),
        DocumentProtectionEdit::ReadOnly => Err(StoreRejection::DocumentProtected),
        DocumentProtectionEdit::Comments => {
            let is_comments_part = pkg
                .part(target_part)
                .is_some_and(|p| p.root.is_wml("comments"));
            if op.is_comment_op()
                || (is_comments_part
                    && !matches!(
                        op,
                        TreeDocOp::AcceptRevisionIds { .. }
                            | TreeDocOp::RejectRevisionIds { .. }
                            | TreeDocOp::SetTrackRevisions { .. }
                    ))
            {
                Ok(())
            } else {
                Err(StoreRejection::DocumentProtected)
            }
        }
        DocumentProtectionEdit::TrackedChanges => {
            if op.is_tracked_authoring_op()
                || op.is_comment_op()
                || matches!(op, TreeDocOp::SetTrackRevisions { enabled: true })
            {
                Ok(())
            } else if op.is_phase2_review_or_comment_op() {
                Err(StoreRejection::DocumentProtected)
            } else {
                Err(StoreRejection::TrackedChangesUnsupported)
            }
        }
        DocumentProtectionEdit::Forms => {
            if is_forms_exempt_op(op) {
                return Ok(());
            }
            if let TreeDocOp::SetDocumentLanguage { .. } = op {
                if index
                    .paragraphs()
                    .iter()
                    .all(|&pid| section_disables_forms_protection(pkg, target_part, index, pid))
                {
                    return Ok(());
                }
                return Err(StoreRejection::DocumentProtected);
            }
            if let TreeDocOp::CompressDrawingImages { targets } = op {
                if compress_batch_unprotected_for_forms(pkg, target_part, index, targets) {
                    return Ok(());
                }
                return Err(StoreRejection::DocumentProtected);
            }
            if let Some(part) = pkg.part(target_part)
                && let Some(drawing_ids) =
                    crate::ops::linked_txbx_affected_drawing_ids(part, index, op)
            {
                if !drawing_ids.is_empty()
                    && drawing_ids
                        .iter()
                        .all(|&id| section_disables_forms_protection(pkg, target_part, index, id))
                {
                    return Ok(());
                }
                return Err(StoreRejection::DocumentProtected);
            }
            if let Some(pid) = op_target_paragraph_id(index, op)
                && section_disables_forms_protection(pkg, target_part, index, pid)
            {
                return Ok(());
            }
            Err(StoreRejection::DocumentProtected)
        }
    }
}
