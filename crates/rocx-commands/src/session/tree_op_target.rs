use super::{
    Arc, BTreeMap, BTreeSet, CommandError, MAX_TEXT_SUMMARY_DEPTH, MasterExpansionState, NodeId,
    NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, PartId, PredecodedMediaEntry, ProbedMediaInfo,
    StoreRejection, TreeDocOp, XmlNamespace, decode_raster_image, part_name_key, probe_raster_dpi,
    probe_svg_dimensions, translate_svg_intrinsic,
};

pub(crate) fn collect_visible_para_text(children: &[OoxmlNode], depth: usize, out: &mut String) {
    if depth > MAX_TEXT_SUMMARY_DEPTH {
        return;
    }
    for child in children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        if is_skipped_visible_elem(elem) {
            continue;
        }
        if elem.kind == NodeKind::Run || (elem.kind == NodeKind::Generic && elem.is_wml("r")) {
            if !run_has_vanish(elem) {
                collect_visible_para_text(&elem.children, depth + 1, out);
            }
            continue;
        }
        if elem.kind == NodeKind::Text || (elem.kind == NodeKind::Generic && elem.is_wml("t")) {
            for text_node in &elem.children {
                if let Some(t) = text_node.as_text() {
                    out.push_str(&t.value);
                }
            }
            continue;
        }
        if elem.kind == NodeKind::Tab || elem.is_wml("tab") {
            out.push('\t');
            continue;
        }
        if elem.kind == NodeKind::HardBreak || elem.is_wml("br") || elem.is_wml("cr") {
            out.push(' ');
            continue;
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
            out.push('\u{FFFC}');
            continue;
        }
        if elem.kind == NodeKind::ContentControl {
            if let Some(content) = elem
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.kind == NodeKind::ContentControlContent || c.is_wml("sdtContent"))
            {
                collect_visible_para_text(&content.children, depth + 1, out);
            }
            continue;
        }
        collect_visible_para_text(&elem.children, depth + 1, out);
    }
}

pub(crate) fn is_skipped_visible_elem(elem: &OoxmlElement) -> bool {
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
        || elem.is_wml("pict")
        || elem.is_wml("txbxContent")
        || (elem.kind == NodeKind::Generic
            && elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "del" | "moveFrom" | "delText" | "delInstrText" | "instrText" | "fldChar"
            ))
}

pub(crate) fn run_has_vanish(run: &OoxmlElement) -> bool {
    let Some(rpr) = run
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::RunProperties || e.is_wml("rPr"))
    else {
        return false;
    };
    rpr.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("vanish"))
        .is_some_and(|v| {
            v.wml_attr("val")
                .is_none_or(|val| !matches!(val, "0" | "false" | "off"))
        })
}

pub(super) fn is_potential_media_part(part_id: &PartId, pkg: &OoxmlPackage) -> bool {
    let lower = part_id.as_str().to_ascii_lowercase();
    if lower.ends_with(".xml") || lower.ends_with(".rels") {
        return false;
    }
    if lower.contains("/media/")
        || lower.ends_with(".svg")
        || lower.ends_with(".png")
        || lower.ends_with(".jpg")
        || lower.ends_with(".jpeg")
        || lower.ends_with(".gif")
        || lower.ends_with(".bmp")
        || lower.ends_with(".webp")
        || lower.ends_with(".jxl")
    {
        return true;
    }
    pkg.content_types()
        .resolve(part_id.as_str())
        .is_some_and(|ct| ct.to_ascii_lowercase().starts_with("image/"))
}

pub(super) fn is_svg_media_payload(part_id: &PartId, pkg: &OoxmlPackage, bytes: &[u8]) -> bool {
    if part_id.as_str().to_ascii_lowercase().ends_with(".svg") {
        return true;
    }
    if pkg
        .content_types()
        .resolve(part_id.as_str())
        .is_some_and(|ct| ct.eq_ignore_ascii_case("image/svg+xml"))
    {
        return true;
    }
    let prefix = std::str::from_utf8(&bytes[..bytes.len().min(512)]).unwrap_or("");
    let trimmed = prefix.trim_start_matches(['\u{FEFF}', ' ', '\t', '\r', '\n']);
    trimmed.starts_with("<svg") || (trimmed.starts_with("<?xml") && trimmed.contains("<svg"))
}

pub(super) fn predecode_and_probe_media(
    bytes: &[u8],
    is_svg: bool,
) -> (Option<PredecodedMediaEntry>, Option<ProbedMediaInfo>) {
    if is_svg {
        let decoded =
            translate_svg_intrinsic(bytes)
                .ok()
                .map(|(w, h, cmds)| PredecodedMediaEntry::Svg {
                    width_px: w,
                    height_px: h,
                    commands: Arc::from(cmds),
                });
        let probed = probe_svg_dimensions(bytes).map(|p| ProbedMediaInfo::Svg {
            width_pt: p.width_pt,
            height_pt: p.height_pt,
            external_refs_stripped: p.rejected_external_refs,
        });
        return (decoded, probed);
    }
    let decoded = decode_raster_image(bytes).ok().map(|raster| {
        let dpi = probe_raster_dpi(bytes);
        PredecodedMediaEntry::Raster {
            raster: Arc::new(raster),
            dpi: Some(dpi),
        }
    });
    let probed = match &decoded {
        Some(PredecodedMediaEntry::Raster { raster, dpi }) => Some(ProbedMediaInfo::Raster {
            width_px: raster.width_px,
            height_px: raster.height_px,
            dpi: *dpi,
        }),
        _ => None,
    };
    (decoded, probed)
}

pub(super) fn remove_media_key_variants<V>(map: &mut BTreeMap<PartId, V>, target_key: &str) {
    let keys: Vec<PartId> = map
        .keys()
        .filter(|k| part_name_key(k.as_str()) == target_key)
        .cloned()
        .collect();
    for k in keys {
        map.remove(&k);
    }
}

pub(super) fn capture_body_top_blocks(pkg: &OoxmlPackage) -> Vec<(NodeId, Arc<OoxmlElement>)> {
    let Some(body) = pkg
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Body || e.is_wml("body"))
    else {
        return Vec::new();
    };
    body.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| !e.is_wml("sectPr"))
        .map(|e| (e.id, Arc::clone(e)))
        .collect()
}

pub(super) fn reconcile_master_expansion_after_body_edit(
    master: &mut MasterExpansionState,
    before_blocks: &[(NodeId, Arc<OoxmlElement>)],
    after_pkg: &OoxmlPackage,
    hint_owner: Option<usize>,
    enforce_guards: bool,
) -> Result<(), CommandError> {
    if !master.expanded || master.entries.is_empty() {
        return Ok(());
    }
    let owner_of_before: BTreeMap<NodeId, usize> = master
        .entries
        .iter()
        .enumerate()
        .flat_map(|(idx, entry)| entry.owned_block_ids.iter().map(move |&id| (id, idx)))
        .collect();
    let leading_of_before: BTreeMap<NodeId, usize> = master
        .entries
        .iter()
        .enumerate()
        .filter_map(|(idx, entry)| Some((entry.leading_break_id?, idx)))
        .collect();
    let trailing_of_before: BTreeMap<NodeId, usize> = master
        .entries
        .iter()
        .enumerate()
        .filter_map(|(idx, entry)| Some((entry.trailing_break_id?, idx)))
        .collect();

    let after_blocks = capture_body_top_blocks(after_pkg);
    let before_by_id: BTreeMap<NodeId, &Arc<OoxmlElement>> =
        before_blocks.iter().map(|(id, elem)| (*id, elem)).collect();
    let after_by_id: BTreeMap<NodeId, &Arc<OoxmlElement>> =
        after_blocks.iter().map(|(id, elem)| (*id, elem)).collect();

    let mut touched_owners: BTreeSet<usize> = BTreeSet::new();
    let mut deleted_owners: BTreeSet<Option<usize>> = BTreeSet::new();
    let mut modified_owners: BTreeSet<Option<usize>> = BTreeSet::new();

    for (bid, b_elem) in before_blocks {
        let after = after_by_id.get(bid);
        if after.is_some_and(|elem| Arc::ptr_eq(b_elem, elem) || b_elem.as_ref() == elem.as_ref()) {
            continue;
        }
        let is_break = leading_of_before.contains_key(bid) || trailing_of_before.contains_key(bid);
        if is_break && enforce_guards {
            let action = if after.is_some() { "modify" } else { "delete" };
            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                format!("cannot {action} subdocument boundary break"),
            )));
        }
        let owner = owner_of_before.get(bid).copied();
        if after.is_some() {
            modified_owners.insert(owner);
        } else {
            deleted_owners.insert(owner);
        }
        if let Some(idx) = owner {
            if enforce_guards && master.entries[idx].locked {
                return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
            }
            touched_owners.insert(idx);
        }
    }

    if enforce_guards {
        if deleted_owners.len() > 1 {
            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                "cannot delete blocks across a subdocument boundary".to_owned(),
            )));
        }
        if let Some(&del_owner) = deleted_owners.iter().next()
            && modified_owners.iter().any(|&m| m != del_owner)
        {
            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                "cannot edit or merge across a subdocument boundary".to_owned(),
            )));
        }
    }

    let mut after_owners: Vec<Option<usize>> = vec![None; after_blocks.len()];
    let mut is_break_pos: Vec<bool> = vec![false; after_blocks.len()];
    for (i, (aid, _)) in after_blocks.iter().enumerate() {
        if leading_of_before.contains_key(aid) || trailing_of_before.contains_key(aid) {
            is_break_pos[i] = true;
        } else if let Some(&owner) = owner_of_before.get(aid) {
            after_owners[i] = Some(owner);
        }
    }

    for i in 0..after_blocks.len() {
        let aid = after_blocks[i].0;
        if is_break_pos[i] || before_by_id.contains_key(&aid) {
            continue;
        }
        let left_owner = if i > 0 {
            let prev_id = after_blocks[i - 1].0;
            if let Some(&lk) = leading_of_before.get(&prev_id) {
                Some(lk)
            } else if trailing_of_before.contains_key(&prev_id) {
                None
            } else {
                after_owners[i - 1]
            }
        } else {
            None
        };
        let (right_owner, at_trailing_break) = following_master_owner(
            &after_blocks[i + 1..],
            &before_by_id,
            &owner_of_before,
            &leading_of_before,
            &trailing_of_before,
        );
        let adjacent_to_break =
            at_trailing_break || (i > 0 && leading_of_before.contains_key(&after_blocks[i - 1].0));
        let assigned = match (left_owner, right_owner) {
            (Some(l), Some(r)) => Some(hint_owner.filter(|&h| h == l || h == r).unwrap_or(l)),
            (Some(k), None) | (None, Some(k))
                if adjacent_to_break
                    || hint_owner == Some(k)
                    || modified_owners.contains(&Some(k))
                    || deleted_owners.contains(&Some(k)) =>
            {
                Some(k)
            }
            _ => None,
        };
        after_owners[i] = assigned;
        if let Some(idx) = assigned {
            if enforce_guards && master.entries[idx].locked {
                return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
            }
            touched_owners.insert(idx);
        }
    }

    let mut new_owned: Vec<Vec<NodeId>> = vec![Vec::new(); master.entries.len()];
    for (i, (aid, _)) in after_blocks.iter().enumerate() {
        if let Some(idx) = after_owners[i] {
            new_owned[idx].push(*aid);
        }
    }

    if enforce_guards {
        validate_expanded_block_owners(&new_owned, &after_owners)?;
    }

    for (idx, entry) in master.entries.iter_mut().enumerate() {
        entry.owned_block_ids = std::mem::take(&mut new_owned[idx]);
        if touched_owners.contains(&idx) && !entry.locked {
            entry.dirty = true;
        }
    }
    Ok(())
}

pub(super) fn following_master_owner(
    blocks: &[(NodeId, Arc<OoxmlElement>)],
    before: &BTreeMap<NodeId, &Arc<OoxmlElement>>,
    owners: &BTreeMap<NodeId, usize>,
    leading: &BTreeMap<NodeId, usize>,
    trailing: &BTreeMap<NodeId, usize>,
) -> (Option<usize>, bool) {
    for (id, _) in blocks {
        if let Some(&owner) = trailing.get(id) {
            return (Some(owner), true);
        }
        if leading.contains_key(id) {
            break;
        }
        if before.contains_key(id) {
            return (owners.get(id).copied(), false);
        }
    }
    (None, false)
}

pub(super) fn validate_expanded_block_owners(
    owned_blocks: &[Vec<NodeId>],
    owners: &[Option<usize>],
) -> Result<(), CommandError> {
    if owned_blocks.iter().any(Vec::is_empty) {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            "cannot delete all blocks of an expanded subdocument".to_owned(),
        )));
    }
    // A boundary or unowned block ends the current contiguous span.
    let mut seen = BTreeSet::new();
    let mut previous = None;
    for &owner in owners {
        if owner != previous
            && let Some(idx) = owner
            && !seen.insert(idx)
        {
            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                "cannot interleave blocks across subdocument boundaries".to_owned(),
            )));
        }
        previous = owner;
    }
    Ok(())
}

pub(super) fn collect_tree_op_target_ids(op: &TreeDocOp, out: &mut Vec<NodeId>) {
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
        | TreeDocOp::InsertZoteroCitation { paragraph_id, .. }
        | TreeDocOp::InsertEquation { paragraph_id, .. }
        | TreeDocOp::InsertDrawing { paragraph_id, .. }
        | TreeDocOp::InsertShape { paragraph_id, .. }
        | TreeDocOp::InsertSmartArt { paragraph_id, .. }
        | TreeDocOp::InsertBarcode { paragraph_id, .. }
        | TreeDocOp::InsertOleObject { paragraph_id, .. }
        | TreeDocOp::InsertEmbeddedMedia { paragraph_id, .. }
        | TreeDocOp::InsertTrackedText { paragraph_id, .. }
        | TreeDocOp::DeleteTrackedRange { paragraph_id, .. }
        | TreeDocOp::SplitParagraphTracked { paragraph_id, .. }
        | TreeDocOp::SetRunPropertiesTracked { paragraph_id, .. }
        | TreeDocOp::SetParagraphPropertiesTracked { paragraph_id, .. } => {
            out.push(*paragraph_id);
        }
        TreeDocOp::DeleteBlock { block_id } => out.push(*block_id),
        TreeDocOp::JoinParagraphs {
            first_id,
            second_id,
        } => {
            out.push(*first_id);
            out.push(*second_id);
        }
        TreeDocOp::JoinParagraphsTracked {
            first_paragraph_id,
            second_paragraph_id,
            ..
        } => {
            out.push(*first_paragraph_id);
            out.push(*second_paragraph_id);
        }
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
        } => {
            if let Some(id) = anchor_paragraph_id {
                out.push(*id);
            }
        }
        TreeDocOp::SetSectionPageSetup(spec) => {
            if let Some(id) = spec.anchor_paragraph_id {
                out.push(id);
            }
        }
        TreeDocOp::InsertTable {
            anchor_block_id, ..
        }
        | TreeDocOp::InsertToc {
            anchor_block_id, ..
        } => out.push(*anchor_block_id),
        TreeDocOp::InsertCaption {
            anchor_paragraph_id,
            ..
        }
        | TreeDocOp::CreateComment {
            anchor_paragraph_id,
            ..
        }
        | TreeDocOp::CreateRichComment {
            anchor_paragraph_id,
            ..
        } => out.push(*anchor_paragraph_id),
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
        } => {
            if let Some(id) = insert_after_paragraph_id {
                out.push(*id);
            }
        }
        TreeDocOp::InsertTableRow { table_id, .. }
        | TreeDocOp::InsertTableRowTracked { table_id, .. }
        | TreeDocOp::InsertTableColumn { table_id, .. }
        | TreeDocOp::DeleteTableColumn { table_id, .. }
        | TreeDocOp::SetTableColumnWidths { table_id, .. }
        | TreeDocOp::SetTableColumnWidthsTracked { table_id, .. }
        | TreeDocOp::SetTableProperties { table_id, .. }
        | TreeDocOp::SetTablePropertiesTracked { table_id, .. }
        | TreeDocOp::SetTableLookAndOptions { table_id, .. }
        | TreeDocOp::SetTableBidiVisual { table_id, .. }
        | TreeDocOp::SetTableColumnProperties { table_id, .. }
        | TreeDocOp::SortTableRows { table_id, .. }
        | TreeDocOp::ConvertTableToText { table_id, .. }
        | TreeDocOp::RefreshTableFormulas { table_id } => out.push(*table_id),
        TreeDocOp::DeleteTableRow { row_id }
        | TreeDocOp::DeleteTableRowTracked { row_id, .. }
        | TreeDocOp::InsertTableCellTracked { row_id, .. }
        | TreeDocOp::SetTableRowHeight { row_id, .. } => {
            out.push(*row_id);
        }
        TreeDocOp::SplitTableCell { cell_id, .. }
        | TreeDocOp::DeleteTableCellTracked { cell_id, .. }
        | TreeDocOp::SetTableCellFormula { cell_id, .. } => out.push(*cell_id),
        TreeDocOp::MergeTableCells { table_id, cell_ids }
        | TreeDocOp::MergeTableCellsTracked {
            table_id, cell_ids, ..
        } => {
            out.push(*table_id);
            out.extend(cell_ids.iter().copied());
        }
        TreeDocOp::SetTableCellBorders { cell_ids, .. }
        | TreeDocOp::SetTableCellFill { cell_ids, .. }
        | TreeDocOp::SetTableCellVerticalAlignment { cell_ids, .. }
        | TreeDocOp::SetTableCellProperties { cell_ids, .. }
        | TreeDocOp::SetTableCellPropertiesTracked { cell_ids, .. } => {
            out.extend(cell_ids.iter().copied());
        }
        TreeDocOp::SetTableRowProperties { row_ids, .. }
        | TreeDocOp::SetTableRowPropertiesTracked { row_ids, .. } => {
            out.extend(row_ids.iter().copied());
        }
        TreeDocOp::MoveTrackedRange {
            source_paragraph_id,
            target_paragraph_id,
            ..
        } => {
            out.push(*source_paragraph_id);
            out.push(*target_paragraph_id);
        }
        TreeDocOp::ConvertTextToTable { paragraph_ids, .. } => {
            out.extend(paragraph_ids.iter().copied());
        }
        TreeDocOp::SetHyperlinkTarget { hyperlink_id, .. }
        | TreeDocOp::RemoveHyperlink { hyperlink_id } => out.push(*hyperlink_id),
        TreeDocOp::SetFieldResult { field_start_id, .. } => out.push(*field_start_id),
        TreeDocOp::ReplaceTocResult { toc_id, .. }
        | TreeDocOp::RemoveToc { toc_id }
        | TreeDocOp::RewriteTocPageNumbers { toc_id, .. } => out.push(*toc_id),
        TreeDocOp::ReplaceIndexResult { index_id, .. } | TreeDocOp::RemoveIndex { index_id } => {
            out.push(*index_id);
        }
        TreeDocOp::ReplaceBibliographyResult {
            bibliography_id, ..
        } => out.push(*bibliography_id),
        TreeDocOp::UpdateZoteroCitation {
            begin_fld_char_id, ..
        }
        | TreeDocOp::ReplaceZoteroBibliography {
            begin_fld_char_id, ..
        } => out.push(*begin_fld_char_id),
        TreeDocOp::UpdateEquation { equation_id, .. }
        | TreeDocOp::RemoveEquation { equation_id } => out.push(*equation_id),
        TreeDocOp::SetLegacyCheckbox { fld_char_id, .. }
        | TreeDocOp::SetLegacyDropdown { fld_char_id, .. }
        | TreeDocOp::SetTextFormFieldDefault { fld_char_id, .. } => out.push(*fld_char_id),
        TreeDocOp::InsertLegacyFormField { paragraph_id, .. } => out.push(*paragraph_id),
        TreeDocOp::InsertContentControl { anchor_id, .. } => out.push(*anchor_id),
        TreeDocOp::SetContentControlValue { sdt_id, .. }
        | TreeDocOp::SetContentControlProperties { sdt_id, .. }
        | TreeDocOp::RemoveContentControl { sdt_id, .. } => out.push(*sdt_id),
        TreeDocOp::InsertRepeatingSectionItem {
            repeating_section_id,
            ..
        } => out.push(*repeating_section_id),
        TreeDocOp::DuplicateRepeatingSectionItem { item_sdt_id, .. }
        | TreeDocOp::RemoveRepeatingSectionItem { item_sdt_id }
        | TreeDocOp::ReorderRepeatingSectionItem { item_sdt_id, .. } => out.push(*item_sdt_id),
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
        | TreeDocOp::SetChartAxisBounds { drawing_id, .. } => out.push(*drawing_id),
        TreeDocOp::LinkTextBoxes {
            source_drawing_id,
            target_drawing_id,
        } => {
            out.push(*source_drawing_id);
            out.push(*target_drawing_id);
        }
        TreeDocOp::CompressDrawingImages { targets } => {
            out.extend(targets.iter().map(|t| t.drawing_id));
        }
        TreeDocOp::UpdateEmbeddedObject { node_id, .. }
        | TreeDocOp::DeleteEmbeddedObject { node_id } => out.push(*node_id),
        TreeDocOp::InsertZoteroBibliography {
            insert_after_paragraph_id: Some(paragraph_id),
            ..
        } => out.push(*paragraph_id),
        TreeDocOp::InsertZoteroBibliography {
            insert_after_paragraph_id: None,
            ..
        }
        | TreeDocOp::UnlinkZoteroFields
        | TreeDocOp::MoveBodyBlockRange { .. }
        | TreeDocOp::ReplaceStoryBlocks { .. }
        | TreeDocOp::SetDocumentLanguage { .. }
        | TreeDocOp::SetSectionPageNumberStart { .. }
        | TreeDocOp::DeleteBookmark { .. }
        | TreeDocOp::RefreshFieldResults { .. }
        | TreeDocOp::SetDocVariable { .. }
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
        | TreeDocOp::RemoveCommentReaction { .. } => {}
    }
}
