use super::{
    Arc, BTreeMap, BTreeSet, BibliographyStore, BookmarkAllocator, CONTENT_TYPE_CORE_PROPERTIES,
    CONTENT_TYPE_EXTENDED_PROPERTIES, CONTENT_TYPE_FONT_TABLE, CONTENT_TYPE_PEOPLE,
    CONTENT_TYPE_SETTINGS, CONTENT_TYPE_WEB_SETTINGS, ChapterRemapCtx, ConvertedMasterBundle,
    ConvertedSubDocument, EngineError, ExtractedRefs, MAX_MASTER_SUBDOCS, MasterSplitSpec, NodeId,
    NodeIdAllocator, NodeKind, NoteKind, OoxmlElement, OoxmlNode, OoxmlPackage, PartId,
    REL_TYPE_CORE_PROPERTIES, REL_TYPE_EXTENDED_PROPERTIES, REL_TYPE_FONT_TABLE, REL_TYPE_PEOPLE,
    REL_TYPE_SETTINGS, REL_TYPE_WEB_SETTINGS, StoreError, TargetMode, WmlBuilder,
    adapt_element_fresh, add_relationship_preserving_id, apply_insert_subdocument,
    attach_missing_bindings, balance_split_review_ranges, body_sect_pr, clean_cloned_base_subdoc,
    clone_sect_children, collect_extracted_refs_from_elem, collect_style_num_ids,
    copy_selected_owner_relationships, copy_theme_from_master, ensure_main_rel_to_part,
    ensure_owner_rel_to_part, ensure_part, ensure_part_rels_binding, extract_comments_from_master,
    extract_hf_parts_from_master, extract_notes_from_master, extract_numbering_from_master,
    find_body, import_styles_from_template, is_subdoc_elem, map_rej_to_store_err,
    merge_subdoc_root_bindings, package_has_subdocs, para_has_non_ppr_content,
    read_bibliography_from_package, remap_cloned_element, replace_element_in_part,
    resolve_main_related_part_id, strip_nested_subdocs_from_elem, styles_part,
    validate_package_invariants, validate_subdoc_target_path,
    write_bibliography_to_package_with_parts,
};

pub(super) fn copy_main_related_xml_part(
    source: &OoxmlPackage,
    out_pkg: &mut OoxmlPackage,
    rel_type: &str,
    default_path: &str,
    canonical_ct: &str,
) -> Result<Option<(PartId, PartId)>, StoreError> {
    let Some(src_id) = resolve_main_related_part_id(source, rel_type, default_path) else {
        return Ok(None);
    };
    let Some(src_part) = source.part(&src_id) else {
        return Ok(None);
    };
    let out_id = PartId::new(default_path)?;
    let mut cloned = src_part.clone();
    cloned.part_id = out_id.clone();
    cloned.content_type = canonical_ct.to_owned();
    ensure_part(out_pkg, cloned)?;
    ensure_main_rel_to_part(out_pkg, rel_type, &out_id)?;
    Ok(Some((src_id, out_id)))
}

pub(super) fn resolve_root_related_part_id(
    pkg: &OoxmlPackage,
    rel_type: &str,
    fallback_path: &str,
) -> Option<PartId> {
    for rel in pkg.relationships().for_owner(None) {
        if rel.rel_type == rel_type
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && pkg.part(target).is_some()
        {
            return Some(target.clone());
        }
    }
    PartId::new(fallback_path)
        .ok()
        .filter(|id| pkg.part(id).is_some())
}

pub(super) fn copy_root_related_xml_part(
    source: &OoxmlPackage,
    out_pkg: &mut OoxmlPackage,
    rel_type: &str,
    default_path: &str,
    canonical_ct: &str,
) -> Result<(), StoreError> {
    let Some(src_id) = resolve_root_related_part_id(source, rel_type, default_path) else {
        return Ok(());
    };
    let Some(src_part) = source.part(&src_id) else {
        return Ok(());
    };
    let out_id = PartId::new(default_path)?;
    let mut cloned = src_part.clone();
    cloned.part_id = out_id.clone();
    cloned.content_type = canonical_ct.to_owned();
    ensure_part(out_pkg, cloned)?;
    ensure_owner_rel_to_part(out_pkg, None, rel_type, &out_id)
}

pub(super) fn copy_review_settings_and_people(
    source: &OoxmlPackage,
    out_pkg: &mut OoxmlPackage,
) -> Result<(), StoreError> {
    if let Some((src_settings_id, out_settings_id)) = copy_main_related_xml_part(
        source,
        out_pkg,
        REL_TYPE_SETTINGS,
        "word/settings.xml",
        CONTENT_TYPE_SETTINGS,
    )? {
        for rel in source.relationships().for_owner(Some(&src_settings_id)) {
            if rel.target_mode == TargetMode::External
                && out_pkg
                    .relationships()
                    .find_by_id(Some(&out_settings_id), &rel.id)
                    .is_none()
            {
                add_relationship_preserving_id(
                    out_pkg,
                    Some(&out_settings_id),
                    &rel.id,
                    &rel.rel_type,
                    &rel.raw_target,
                    TargetMode::External,
                )?;
            }
        }
    }
    let _ = copy_main_related_xml_part(
        source,
        out_pkg,
        REL_TYPE_PEOPLE,
        "word/people.xml",
        CONTENT_TYPE_PEOPLE,
    )?;
    let _ = copy_main_related_xml_part(
        source,
        out_pkg,
        REL_TYPE_FONT_TABLE,
        "word/fontTable.xml",
        CONTENT_TYPE_FONT_TABLE,
    )?;
    Ok(())
}

pub(super) fn copy_master_extra_metadata_parts(
    source: &OoxmlPackage,
    out_pkg: &mut OoxmlPackage,
) -> Result<(), StoreError> {
    let _ = copy_main_related_xml_part(
        source,
        out_pkg,
        REL_TYPE_WEB_SETTINGS,
        "word/webSettings.xml",
        CONTENT_TYPE_WEB_SETTINGS,
    )?;
    copy_root_related_xml_part(
        source,
        out_pkg,
        REL_TYPE_CORE_PROPERTIES,
        "docProps/core.xml",
        CONTENT_TYPE_CORE_PROPERTIES,
    )?;
    copy_root_related_xml_part(
        source,
        out_pkg,
        REL_TYPE_EXTENDED_PROPERTIES,
        "docProps/app.xml",
        CONTENT_TYPE_EXTENDED_PROPERTIES,
    )?;
    Ok(())
}

pub(super) fn is_empty_sect_elem(elem: &OoxmlElement) -> bool {
    let has_sect = (elem.kind == NodeKind::Paragraph || elem.is_wml("p"))
        && elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|ppr| {
                (ppr.kind == NodeKind::ParagraphProperties || ppr.is_wml("pPr"))
                    && ppr
                        .children
                        .iter()
                        .filter_map(OoxmlNode::as_element)
                        .any(|c| c.is_wml("sectPr"))
            });
    has_sect
        && !elem.children.iter().any(|c| match c {
            OoxmlNode::Element(ce) => !ce.is_wml("pPr"),
            OoxmlNode::Text(t) => !t.value.trim().is_empty(),
        })
}

pub(super) fn extract_para_ppr_sect_pr(elem: &OoxmlElement) -> Option<Arc<OoxmlElement>> {
    if !(elem.kind == NodeKind::Paragraph || elem.is_wml("p")) {
        return None;
    }
    let ppr = elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.kind == NodeKind::ParagraphProperties || c.is_wml("pPr"))?;
    ppr.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("sectPr"))
        .cloned()
}

pub(super) fn strip_para_ppr_sect_pr(elem: &Arc<OoxmlElement>) -> Arc<OoxmlElement> {
    if !(elem.kind == NodeKind::Paragraph || elem.is_wml("p")) {
        return Arc::clone(elem);
    }
    let mut changed = false;
    let next_children: Vec<OoxmlNode> = elem
        .children
        .iter()
        .map(|child| {
            let Some(ppr) = child.as_element() else {
                return child.clone();
            };
            if !(ppr.kind == NodeKind::ParagraphProperties || ppr.is_wml("pPr")) {
                return child.clone();
            }
            let filtered: Vec<OoxmlNode> = ppr
                .children
                .iter()
                .filter(|c| c.as_element().is_none_or(|e| !e.is_wml("sectPr")))
                .cloned()
                .collect();
            if filtered.len() != ppr.children.len() {
                changed = true;
                OoxmlNode::Element(ppr.with_children(filtered))
            } else {
                child.clone()
            }
        })
        .collect();
    if changed {
        elem.with_children(next_children)
    } else {
        Arc::clone(elem)
    }
}

/// Extracts `block_ids` from `master`'s `w:body` (plus optional `trailing_sect_pr`) into a
/// standalone subdocument [`OoxmlPackage`], preserving `base_subdoc` metadata or inheriting
/// `master`'s `styles.xml` and theme, copying only referenced media/H-F/notes/comments/numbering/bibliography.
pub fn extract_blocks_to_subdocument_package(
    master: &OoxmlPackage,
    block_ids: &[NodeId],
    trailing_sect_pr: Option<&OoxmlElement>,
    base_subdoc: Option<&OoxmlPackage>,
) -> Result<OoxmlPackage, StoreError> {
    let master_body = find_body(master.main_part()).map_err(map_rej_to_store_err)?;
    let mut by_id: BTreeMap<NodeId, &Arc<OoxmlElement>> = BTreeMap::new();
    for child in &master_body.children {
        if let Some(ce) = child.as_element() {
            by_id.insert(ce.id, ce);
        }
    }

    let mut slice = Vec::with_capacity(block_ids.len());
    for &bid in block_ids {
        let elem = by_id.get(&bid).ok_or_else(|| {
            StoreError::InvalidArgs(format!(
                "block `{}` not found in master document body",
                bid.0
            ))
        })?;
        slice.push(Arc::clone(elem));
    }
    extract_block_slice_to_subdocument_package(master, &slice, trailing_sect_pr, base_subdoc)
}

pub(super) fn extract_block_slice_to_subdocument_package(
    master: &OoxmlPackage,
    blocks: &[Arc<OoxmlElement>],
    trailing_sect_pr: Option<&OoxmlElement>,
    base_subdoc: Option<&OoxmlPackage>,
) -> Result<OoxmlPackage, StoreError> {
    let mut raw_blocks = Vec::with_capacity(blocks.len());
    for elem in blocks {
        if elem.is_wml("sectPr") || is_subdoc_elem(elem) {
            continue;
        }
        let stripped = strip_nested_subdocs_from_elem(elem, 0);
        if (stripped.kind == NodeKind::Paragraph || stripped.is_wml("p"))
            && !Arc::ptr_eq(&stripped, elem)
            && !para_has_non_ppr_content(&stripped)
        {
            continue;
        }
        raw_blocks.push(stripped);
    }

    let lead_trim = raw_blocks
        .iter()
        .position(|e| !is_empty_sect_elem(e))
        .unwrap_or(raw_blocks.len());
    if lead_trim > 0 {
        raw_blocks.drain(0..lead_trim);
    }
    while raw_blocks.last().is_some_and(|e| is_empty_sect_elem(e)) {
        raw_blocks.pop();
    }

    let src_builder = WmlBuilder::for_part(master.main_part());
    let mut tmp_alloc = NodeIdAllocator::new();
    balance_split_review_ranges(&mut raw_blocks, &src_builder, &mut tmp_alloc);

    let mut copied_parts = BTreeMap::new();
    let (mut out_pkg, base_had_bib) = if let Some(base) = base_subdoc {
        let mut cloned = base.clone();
        let had_bib = clean_cloned_base_subdoc(&mut cloned)?;
        import_styles_from_template(&mut cloned, master, None, false, false)
            .map_err(map_rej_to_store_err)?;
        (cloned, had_bib)
    } else {
        let mut blank = OoxmlPackage::new_blank();
        if let Some(master_styles) = styles_part(master) {
            let styles_id = styles_part(&blank)
                .map(|s| s.part_id.clone())
                .unwrap_or_else(|| PartId::new("word/styles.xml").expect("styles path"));
            let mut cloned_styles = master_styles.clone();
            cloned_styles.part_id = styles_id;
            ensure_part(&mut blank, cloned_styles)?;
        }
        copy_theme_from_master(master, &mut blank, &mut copied_parts)?;
        copy_review_settings_and_people(master, &mut blank)?;
        (blank, false)
    };

    let mut refs = ExtractedRefs::default();
    for blk in &raw_blocks {
        collect_extracted_refs_from_elem(blk, &mut refs, 0);
    }
    if let Some(sect) = trailing_sect_pr {
        collect_extracted_refs_from_elem(sect, &mut refs, 0);
    }

    let mut bookmarks = BookmarkAllocator::from_package(&out_pkg);
    let hf_rids = std::mem::take(&mut refs.hf_rids);
    let mut body_rid_map = extract_hf_parts_from_master(
        master,
        &mut out_pkg,
        &hf_rids,
        &mut refs,
        &mut bookmarks,
        &mut copied_parts,
    )?;

    let fn_ids = std::mem::take(&mut refs.fn_ids);
    extract_notes_from_master(
        master,
        &mut out_pkg,
        NoteKind::Footnote,
        &fn_ids,
        &mut refs,
        &mut bookmarks,
        &mut copied_parts,
    )?;
    let en_ids = std::mem::take(&mut refs.en_ids);
    extract_notes_from_master(
        master,
        &mut out_pkg,
        NoteKind::Endnote,
        &en_ids,
        &mut refs,
        &mut bookmarks,
        &mut copied_parts,
    )?;
    let comment_ids = std::mem::take(&mut refs.comment_ids);
    extract_comments_from_master(
        master,
        &mut out_pkg,
        &comment_ids,
        &mut refs,
        &mut bookmarks,
        &mut copied_parts,
    )?;

    let master_main = master.main_part_id();
    let out_main = out_pkg.main_part_id().clone();
    let empty_ctx = ChapterRemapCtx::default();
    let direct_rid_map = copy_selected_owner_relationships(
        &mut out_pkg,
        master,
        master_main,
        &out_main,
        &refs.body_rids,
        &empty_ctx,
        &mut bookmarks,
        &mut copied_parts,
    )?;
    body_rid_map.extend(direct_rid_map);

    collect_style_num_ids(master, &refs.style_ids, &mut refs.num_ids);
    extract_numbering_from_master(
        master,
        &mut out_pkg,
        &refs.num_ids,
        &mut bookmarks,
        &mut copied_parts,
    )?;

    let master_bib = read_bibliography_from_package(master);
    if !refs.bib_tags.is_empty() || base_had_bib {
        let mut filtered = BibliographyStore {
            selected_style: master_bib.selected_style,
            ..BibliographyStore::default()
        };
        for tag in &refs.bib_tags {
            if let Some(src) = master_bib.sources.get(tag) {
                filtered.sources.insert(tag.clone(), src.clone());
            }
        }
        if !filtered.sources.is_empty() || base_had_bib {
            write_bibliography_to_package_with_parts(&mut out_pkg, &filtered)?;
        }
    }

    let extra_bindings = merge_subdoc_root_bindings(&mut out_pkg, master)?;
    let mut main_part = out_pkg.main_part().clone();
    ensure_part_rels_binding(&mut main_part);
    let out_body = find_body(&main_part).map_err(map_rej_to_store_err)?.clone();
    let fallback_sect = body_sect_pr(&out_body).cloned();
    let builder = WmlBuilder::for_part(&main_part);
    let mut alloc = NodeIdAllocator::from_part(&main_part);
    let ctx = ChapterRemapCtx {
        rid_map: body_rid_map,
        ..ChapterRemapCtx::default()
    };

    let mut next_children = Vec::with_capacity(raw_blocks.len() + 1);
    for blk in &raw_blocks {
        let remapped = remap_cloned_element(blk, &ctx, &builder, &mut alloc, 0);
        let with_bindings = attach_missing_bindings(remapped, &extra_bindings);
        next_children.push(OoxmlNode::Element(with_bindings));
    }

    if let Some(sect) = trailing_sect_pr {
        let (sect_children, bindings) =
            clone_sect_children(Some(sect), false, &builder, &mut alloc);
        let sect_elem = builder.generic_wml(alloc.alloc(), "sectPr", Vec::new(), sect_children);
        let sect_elem = attach_missing_bindings(sect_elem, &bindings);
        let remapped_sect = remap_cloned_element(&sect_elem, &ctx, &builder, &mut alloc, 0);
        let remapped_sect = attach_missing_bindings(remapped_sect, &extra_bindings);
        next_children.push(OoxmlNode::Element(remapped_sect));
    } else if let Some(base_sect) = fallback_sect {
        let remapped_sect = adapt_element_fresh(&base_sect, &builder, &mut alloc);
        next_children.push(OoxmlNode::Element(remapped_sect));
    }

    let updated_body = out_body.with_children(next_children);
    let index = crate::tree::PartIndex::build(&main_part);
    let updated_main = replace_element_in_part(&main_part, &index, out_body.id, updated_body)
        .map_err(map_rej_to_store_err)?;
    ensure_part(&mut out_pkg, updated_main)?;
    validate_package_invariants(&out_pkg)?;
    Ok(out_pkg)
}

/// Converts a monolithic `source` package into a master document plus standalone subdocument packages
/// defined by `splits`, without mutating `source`.
///
/// When `keep_preamble_in_master` is `true` and `splits[0].start_block_idx > 0`, leading blocks
/// `0..splits[0].start_block_idx` are retained in `master_package` before the `<w:subDoc>` links;
/// when `keep_preamble_in_master` is `false`, no preamble blocks are retained in `master_package`
/// (`preamble_block_count == 0`).
pub fn build_master_document_from_splits(
    source: &OoxmlPackage,
    splits: &[MasterSplitSpec],
    keep_preamble_in_master: bool,
) -> Result<ConvertedMasterBundle, StoreError> {
    if package_has_subdocs(source) {
        return Err(StoreError::InvalidArgs(
            "cannot convert a package that already contains subdocuments".to_owned(),
        ));
    }
    if splits.is_empty() {
        return Err(StoreError::InvalidArgs(
            "at least one split specification is required".to_owned(),
        ));
    }
    if splits.len() > MAX_MASTER_SUBDOCS {
        return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
            format!("master document chapters exceed limit of {MAX_MASTER_SUBDOCS}"),
        )));
    }

    let src_body = find_body(source.main_part()).map_err(map_rej_to_store_err)?;
    let body_trailing_sect_pr = body_sect_pr(src_body).cloned();
    let movable_len = src_body
        .children
        .iter()
        .position(|n| n.as_element().is_some_and(|e| e.is_wml("sectPr")))
        .unwrap_or(src_body.children.len());
    let movable_blocks: Vec<Arc<OoxmlElement>> = src_body.children[..movable_len]
        .iter()
        .filter_map(OoxmlNode::as_element)
        .cloned()
        .collect();

    let mut seen_uris = BTreeSet::new();
    for (idx, spec) in splits.iter().enumerate() {
        validate_subdoc_target_path(&spec.target_uri).map_err(map_rej_to_store_err)?;
        if !seen_uris.insert(spec.target_uri.to_ascii_lowercase()) {
            return Err(StoreError::InvalidArgs(format!(
                "duplicate subdocument target `{}`",
                spec.target_uri
            )));
        }
        if spec.start_block_idx >= spec.end_block_idx || spec.end_block_idx > movable_blocks.len() {
            return Err(StoreError::InvalidArgs(format!(
                "invalid split range {}..{} for {} body blocks",
                spec.start_block_idx,
                spec.end_block_idx,
                movable_blocks.len()
            )));
        }
        if idx > 0 && splits[idx - 1].end_block_idx > spec.start_block_idx {
            return Err(StoreError::InvalidArgs(format!(
                "overlapping or out-of-order split ranges at index {idx}"
            )));
        }
    }

    let sect_positions: Vec<(usize, Arc<OoxmlElement>)> = movable_blocks
        .iter()
        .enumerate()
        .filter_map(|(idx, elem)| extract_para_ppr_sect_pr(elem).map(|sect| (idx, sect)))
        .collect();

    let mut subdocuments = Vec::with_capacity(splits.len());
    for spec in splits {
        let last_idx = spec.end_block_idx - 1;
        let pos = sect_positions.partition_point(|&(idx, _)| idx < last_idx);
        let (effective_sect, owned_slice): (Option<&OoxmlElement>, Option<Vec<Arc<OoxmlElement>>>) =
            match sect_positions.get(pos) {
                Some((idx, sect)) if *idx == last_idx => {
                    let mut modified =
                        movable_blocks[spec.start_block_idx..spec.end_block_idx].to_vec();
                    if let Some(last) = modified.last_mut() {
                        *last = strip_para_ppr_sect_pr(last);
                    }
                    (Some(sect.as_ref()), Some(modified))
                }
                Some((_, sect)) => (Some(sect.as_ref()), None),
                None => (body_trailing_sect_pr.as_deref(), None),
            };
        let slice = owned_slice
            .as_deref()
            .unwrap_or(&movable_blocks[spec.start_block_idx..spec.end_block_idx]);
        let package =
            extract_block_slice_to_subdocument_package(source, slice, effective_sect, None)?;
        subdocuments.push(ConvertedSubDocument {
            target_uri: spec.target_uri.clone(),
            start_block_idx: spec.start_block_idx,
            end_block_idx: spec.end_block_idx,
            package,
        });
    }

    let preamble_end = if keep_preamble_in_master {
        splits[0].start_block_idx
    } else {
        0
    };
    let mut master_package = extract_block_slice_to_subdocument_package(
        source,
        &movable_blocks[..preamble_end],
        body_trailing_sect_pr.as_deref(),
        None,
    )?;
    let preamble_block_count = find_body(master_package.main_part())
        .map_err(map_rej_to_store_err)?
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| !e.is_wml("sectPr"))
        .count();

    copy_master_extra_metadata_parts(source, &mut master_package)?;
    for spec in splits {
        apply_insert_subdocument(&mut master_package, None, &spec.target_uri)
            .map_err(map_rej_to_store_err)?;
    }
    validate_package_invariants(&master_package)?;

    Ok(ConvertedMasterBundle {
        master_package,
        subdocuments,
        preamble_block_count,
    })
}
