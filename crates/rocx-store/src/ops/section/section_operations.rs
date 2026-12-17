use super::{
    AppliedOpSummary, Arc, DEFAULT_HF_MARGIN_TWIPS, HeaderFooterKind, HeaderFooterSlotSummary,
    HeaderFooterType, ImpactClass, LineNumberRestart, LineNumberingSpec, MAX_TWIPS_SIGNED, NodeId,
    NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, PartId, PartIndex,
    SectionBreakType, SectionHeaderFooterSummary, SectionScopeSelector, SectionTarget,
    SectionTargetEntry, SectionWriteSpec, StoreRejection, TreeDocOp, WmlBuilder, XmlNamespace,
    ancestor_sdt_lock, body_sect_pr, clone_subtree_fresh_ids, collect_mid_body_section_owners,
    commit_part_to_package, find_body, find_element_indexed, find_governing_section_owner,
    find_ppr, is_inside_table, metrics_of_section, parse_i32_bytes, ppr_has_revision_markup,
    remove_sect_child, remove_wml_attr, replace_element_in_part, sect_child, settings_part_id,
    subtree_has_revision_markup, update_paragraph_with_ppr_children, update_sect_pr,
    upsert_sect_child, upsert_wml_attr, validate_content_box, validate_section_spec,
};

pub(super) fn resolve_section_targets(
    part: &OoxmlPart,
    index: &PartIndex,
    body: &OoxmlElement,
    selector: SectionScopeSelector,
) -> Result<Vec<SectionTargetEntry>, StoreRejection> {
    match selector {
        SectionScopeSelector::Index(sec_idx) => {
            let mids = collect_mid_body_section_owners(part);
            if let Some((pid, sect)) = mids.get(sec_idx) {
                Ok(vec![(
                    SectionTarget::ParagraphMark(*pid),
                    Some(Arc::clone(sect)),
                )])
            } else if sec_idx == mids.len() {
                Ok(vec![(
                    SectionTarget::BodyTrailing,
                    body_sect_pr(body).cloned(),
                )])
            } else {
                Err(StoreRejection::OutOfBounds)
            }
        }
        SectionScopeSelector::Anchor(anchor_id) => {
            let anchor =
                find_element_indexed(part, index, anchor_id).ok_or(StoreRejection::NodeNotFound)?;
            if anchor.kind != NodeKind::Paragraph {
                return Err(StoreRejection::InvalidOperation(
                    "anchor_paragraph_id is not a paragraph".to_owned(),
                ));
            }
            let loc = index
                .location(anchor_id)
                .ok_or(StoreRejection::NodeNotFound)?;
            if loc.story_root != body.id {
                return Err(StoreRejection::InvalidOperation(
                    "anchor_paragraph_id must belong to the main body story".to_owned(),
                ));
            }
            if let Some((owner_id, sect)) = find_governing_section_owner(part, anchor_id) {
                Ok(vec![(SectionTarget::ParagraphMark(owner_id), Some(sect))])
            } else {
                Ok(vec![(
                    SectionTarget::BodyTrailing,
                    body_sect_pr(body).cloned(),
                )])
            }
        }
        SectionScopeSelector::All => {
            let mut list: Vec<SectionTargetEntry> = collect_mid_body_section_owners(part)
                .into_iter()
                .map(|(pid, s)| (SectionTarget::ParagraphMark(pid), Some(s)))
                .collect();
            list.push((SectionTarget::BodyTrailing, body_sect_pr(body).cloned()));
            Ok(list)
        }
    }
}

pub(super) fn validate_section_targets_writable(
    part: &OoxmlPart,
    index: &PartIndex,
    targets: &[SectionTargetEntry],
) -> Result<(), StoreRejection> {
    for (target, existing) in targets {
        if let SectionTarget::ParagraphMark(pid) = target
            && ancestor_sdt_lock(part, index, *pid).content_locked
        {
            return Err(StoreRejection::ContentControlLocked);
        }
        if existing.as_deref().is_some_and(subtree_has_revision_markup) {
            return Err(StoreRejection::TrackedChangesUnsupported);
        }
    }
    Ok(())
}

pub(super) fn write_section_targets<F>(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    part: OoxmlPart,
    targets: Vec<SectionTargetEntry>,
    alloc: &mut NodeIdAllocator,
    mut build_next_sect: F,
) -> Result<AppliedOpSummary, StoreRejection>
where
    F: FnMut(
        Option<&Arc<OoxmlElement>>,
        &WmlBuilder,
        &mut NodeIdAllocator,
    ) -> Option<Arc<OoxmlElement>>,
{
    let builder = WmlBuilder::for_part(&part);
    let mut updated_part = part;
    let mut working_index = index.clone();
    let mut dirty = Vec::new();

    for (target, existing) in targets {
        let Some(next_sect) = build_next_sect(existing.as_ref(), &builder, alloc) else {
            continue;
        };
        match target {
            SectionTarget::ParagraphMark(pid) => {
                let para = find_element_indexed(&updated_part, &working_index, pid)
                    .ok_or(StoreRejection::NodeNotFound)?
                    .clone();
                let mut next_ppr_children: Vec<OoxmlNode> = find_ppr(&para)
                    .map_or(&[][..], |(_, p)| &p.children)
                    .iter()
                    .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("sectPr")))
                    .cloned()
                    .collect();
                next_ppr_children.push(OoxmlNode::Element(next_sect));
                let updated_para =
                    update_paragraph_with_ppr_children(&para, next_ppr_children, &builder, alloc);
                updated_part =
                    replace_element_in_part(&updated_part, &working_index, pid, updated_para)?;
                dirty.push(pid);
            }
            SectionTarget::BodyTrailing => {
                let cur_body = find_body(&updated_part)?.clone();
                let mut next_body_children: Vec<OoxmlNode> = cur_body
                    .children
                    .iter()
                    .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("sectPr")))
                    .cloned()
                    .collect();
                let sect_id = next_sect.id;
                next_body_children.push(OoxmlNode::Element(next_sect));
                let updated_body = cur_body.with_children(next_body_children);
                updated_part = replace_element_in_part(
                    &updated_part,
                    &working_index,
                    cur_body.id,
                    updated_body,
                )?;
                dirty.push(sect_id);
            }
        }
        working_index = PartIndex::build(&updated_part);
    }

    commit_part_to_package(pkg, index, updated_part);
    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: dirty,
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn apply_set_section_properties(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    spec: &SectionWriteSpec,
    selector: SectionScopeSelector,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_section_spec(spec)?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let body = find_body(&part)?;

    let targets = resolve_section_targets(&part, index, body, selector)?;
    validate_section_targets_writable(&part, index, &targets)?;
    for (_, existing) in &targets {
        validate_content_box(metrics_of_section(existing.as_ref()), spec)?;
    }

    write_section_targets(
        pkg,
        index,
        target_part,
        part,
        targets,
        alloc,
        |existing, builder, alloc| Some(update_sect_pr(existing, spec, builder, alloc)),
    )
}

pub(super) fn build_ln_num_type_elem(
    spec: &LineNumberingSpec,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut attrs = vec![
        builder.attr("countBy", spec.count_by.to_string()),
        builder.attr("start", spec.start.to_string()),
    ];
    if let Some(dist) = spec.distance_twips {
        attrs.push(builder.attr("distance", dist.to_string()));
    }
    attrs.push(builder.attr("restart", spec.restart.as_wml_str()));
    builder.generic_wml(alloc.alloc(), "lnNumType", attrs, Vec::new())
}

pub(super) fn apply_set_section_line_numbering(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    anchor_paragraph_id: Option<NodeId>,
    spec: Option<&LineNumberingSpec>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if let Some(ln) = spec {
        ln.validate()
            .map_err(|err| StoreRejection::InvalidArgs(err.to_string()))?;
    }
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let body = find_body(&part)?;
    let selector =
        anchor_paragraph_id.map_or(SectionScopeSelector::All, SectionScopeSelector::Anchor);
    let targets = resolve_section_targets(&part, index, body, selector)?;
    validate_section_targets_writable(&part, index, &targets)?;

    write_section_targets(
        pkg,
        index,
        target_part,
        part,
        targets,
        alloc,
        |existing, builder, alloc| {
            let Some(ln) = spec else {
                let prev = existing?;
                sect_child(prev, "lnNumType")?;
                let mut children = prev.children.to_vec();
                remove_sect_child(&mut children, "lnNumType");
                return Some(prev.with_children(children));
            };
            let base = match existing {
                Some(prev) => Arc::clone(prev),
                None => update_sect_pr(None, &SectionWriteSpec::default(), builder, alloc),
            };
            let mut children = base.children.to_vec();
            let ln_elem = build_ln_num_type_elem(ln, builder, alloc);
            upsert_sect_child(&mut children, "lnNumType", ln_elem);
            Some(base.with_children(children))
        },
    )
}

pub(super) fn apply_set_section_page_number_start(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    start: Option<u32>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if let Some(n) = start
        && !(1..=10_000).contains(&n)
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "first page number {n} must be within 1..=10000"
        )));
    }
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let body = find_body(&part)?;
    let targets = resolve_section_targets(&part, index, body, SectionScopeSelector::Index(0))?;
    validate_section_targets_writable(&part, index, &targets)?;

    write_section_targets(
        pkg,
        index,
        target_part,
        part,
        targets,
        alloc,
        |existing, builder, alloc| match start {
            Some(n) => {
                let base = match existing {
                    Some(prev) => Arc::clone(prev),
                    None => update_sect_pr(None, &SectionWriteSpec::default(), builder, alloc),
                };
                let mut children = base.children.to_vec();
                let prev_pg = sect_child(&base, "pgNumType");
                let attrs = upsert_wml_attr(
                    prev_pg.map_or(&[][..], |e| &e.attributes),
                    "start",
                    n.to_string(),
                    builder,
                );
                let pg_elem = if let Some(e) = prev_pg {
                    builder.elem(
                        alloc.alloc(),
                        e.kind,
                        &e.local_name,
                        attrs,
                        e.children.to_vec(),
                    )
                } else {
                    builder.elem(
                        alloc.alloc(),
                        NodeKind::Generic,
                        "pgNumType",
                        attrs,
                        Vec::new(),
                    )
                };
                upsert_sect_child(&mut children, "pgNumType", pg_elem);
                Some(base.with_children(children))
            }
            None => {
                let prev = existing?;
                let pg = sect_child(prev, "pgNumType")?;
                let attrs = remove_wml_attr(&pg.attributes, "start");
                let mut children = prev.children.to_vec();
                if attrs.is_empty() && pg.children.is_empty() {
                    remove_sect_child(&mut children, "pgNumType");
                } else {
                    let pg_elem = builder.elem(
                        alloc.alloc(),
                        pg.kind,
                        &pg.local_name,
                        attrs,
                        pg.children.to_vec(),
                    );
                    upsert_sect_child(&mut children, "pgNumType", pg_elem);
                }
                Some(prev.with_children(children))
            }
        },
    )
}

pub(super) fn clone_sect_without_change(
    sect: Option<&Arc<OoxmlElement>>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let Some(src) = sect else {
        return update_sect_pr(None, &SectionWriteSpec::default(), builder, alloc);
    };
    let children: Vec<OoxmlNode> = src
        .children
        .iter()
        .filter_map(|c| {
            let ce = c.as_element()?;
            if ce.is_wml("sectPrChange") {
                None
            } else {
                Some(OoxmlNode::Element(clone_subtree_fresh_ids(ce, alloc)))
            }
        })
        .collect();
    builder.elem(
        alloc.alloc(),
        src.kind,
        &src.local_name,
        src.attributes.to_vec(),
        children,
    )
}

pub(super) fn with_break_type(
    sect: Option<&Arc<OoxmlElement>>,
    break_type: SectionBreakType,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let base = match sect {
        Some(existing) => Arc::clone(existing),
        None => update_sect_pr(None, &SectionWriteSpec::default(), builder, alloc),
    };
    let mut children: Vec<OoxmlNode> = base
        .children
        .iter()
        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("type")))
        .cloned()
        .collect();
    if let Some(val) = break_type.as_wml_str() {
        let type_elem = builder.generic_wml(
            alloc.alloc(),
            "type",
            vec![builder.attr("val", val)],
            Vec::new(),
        );
        upsert_sect_child(&mut children, "type", type_elem);
    }
    base.with_children(children)
}

pub(super) fn apply_set_section_mark(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    paragraph_id: NodeId,
    break_type: Option<SectionBreakType>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = find_element_indexed(&part, index, paragraph_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if para.kind != NodeKind::Paragraph {
        return Err(StoreRejection::InvalidOperation(
            "SetSectionMark targets must be a paragraph".to_owned(),
        ));
    }
    if is_inside_table(&part, index, paragraph_id) {
        return Err(StoreRejection::InvalidOperation(
            "cannot place section mark inside a table".to_owned(),
        ));
    }
    if ppr_has_revision_markup(&para) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    if ancestor_sdt_lock(&part, index, paragraph_id).content_locked {
        return Err(StoreRejection::ContentControlLocked);
    }
    if find_ppr(&para).is_some_and(|(_, ppr)| sect_child(ppr, "sectPr").is_some()) {
        return Err(StoreRejection::InvalidOperation(
            "paragraph already carries a section mark".to_owned(),
        ));
    }

    let body = find_body(&part)?;
    let loc = index
        .location(paragraph_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    if loc.story_root != body.id {
        return Err(StoreRejection::InvalidOperation(
            "section marks are only valid in the main body story".to_owned(),
        ));
    }
    let builder = WmlBuilder::for_part(&part);

    let (following_owner, governing_sect) = match find_governing_section_owner(&part, paragraph_id)
    {
        Some((owner_id, sect)) => (Some(owner_id), Some(sect)),
        None => (None, body_sect_pr(body).cloned()),
    };

    if governing_sect
        .as_deref()
        .is_some_and(subtree_has_revision_markup)
    {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }

    let minted_sect = clone_sect_without_change(governing_sect.as_ref(), &builder, alloc);
    let minted_sect_id = minted_sect.id;
    let mut next_ppr_children = find_ppr(&para).map_or_else(Vec::new, |(_, p)| p.children.to_vec());
    next_ppr_children.push(OoxmlNode::Element(minted_sect));
    let updated_para =
        update_paragraph_with_ppr_children(&para, next_ppr_children, &builder, alloc);

    let mut updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    let mut working_index = PartIndex::build(&updated_part);

    if let Some(bt) = break_type {
        match following_owner {
            Some(owner_id) => {
                let owner_para = find_element_indexed(&updated_part, &working_index, owner_id)
                    .ok_or(StoreRejection::NodeNotFound)?
                    .clone();
                let next_sect = with_break_type(governing_sect.as_ref(), bt, &builder, alloc);
                let mut owner_ppr: Vec<OoxmlNode> = find_ppr(&owner_para)
                    .map_or(&[][..], |(_, p)| &p.children)
                    .iter()
                    .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("sectPr")))
                    .cloned()
                    .collect();
                owner_ppr.push(OoxmlNode::Element(next_sect));
                let updated_owner =
                    update_paragraph_with_ppr_children(&owner_para, owner_ppr, &builder, alloc);
                updated_part = replace_element_in_part(
                    &updated_part,
                    &working_index,
                    owner_id,
                    updated_owner,
                )?;
            }
            None => {
                let cur_body = find_body(&updated_part)?.clone();
                let next_sect = with_break_type(governing_sect.as_ref(), bt, &builder, alloc);
                let mut next_body_children: Vec<OoxmlNode> = cur_body
                    .children
                    .iter()
                    .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("sectPr")))
                    .cloned()
                    .collect();
                next_body_children.push(OoxmlNode::Element(next_sect));
                let updated_body = cur_body.with_children(next_body_children);
                updated_part = replace_element_in_part(
                    &updated_part,
                    &working_index,
                    cur_body.id,
                    updated_body,
                )?;
            }
        }
        working_index = PartIndex::build(&updated_part);
    }

    *index = working_index;
    Arc::make_mut(&mut pkg.parts).insert(updated_part.part_id.clone(), updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: vec![paragraph_id],
        created_nodes: vec![minted_sect_id],
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(crate) fn apply_section_op(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    op: &TreeDocOp,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    match op {
        TreeDocOp::SetSectionProperties {
            page_width_twips,
            page_height_twips,
            orientation,
            margin_top_twips,
            margin_right_twips,
            margin_bottom_twips,
            margin_left_twips,
            anchor_paragraph_id,
        } => {
            let spec = SectionWriteSpec {
                page_width: *page_width_twips,
                page_height: *page_height_twips,
                orientation: *orientation,
                margin_top: *margin_top_twips,
                margin_right: *margin_right_twips,
                margin_bottom: *margin_bottom_twips,
                margin_left: *margin_left_twips,
                ..SectionWriteSpec::default()
            };
            apply_set_section_properties(
                pkg,
                index,
                target_part,
                &spec,
                anchor_paragraph_id.map_or(SectionScopeSelector::All, SectionScopeSelector::Anchor),
                alloc,
            )
        }
        TreeDocOp::SetSectionExtendedProperties {
            gutter_twips,
            rtl_gutter,
            vertical_align,
            columns,
            page_borders,
            anchor_paragraph_id,
        } => {
            let spec = SectionWriteSpec {
                gutter: *gutter_twips,
                rtl_gutter: *rtl_gutter,
                vertical_align: *vertical_align,
                columns: columns.clone(),
                page_borders: page_borders.as_deref().cloned(),
                ..SectionWriteSpec::default()
            };
            apply_set_section_properties(
                pkg,
                index,
                target_part,
                &spec,
                anchor_paragraph_id.map_or(SectionScopeSelector::All, SectionScopeSelector::Anchor),
                alloc,
            )
        }
        TreeDocOp::SetSectionPageSetup(setup) => {
            let spec = SectionWriteSpec {
                page_width: setup.page_width_twips,
                page_height: setup.page_height_twips,
                orientation: setup.orientation,
                margin_top: setup.margin_top_twips,
                margin_right: setup.margin_right_twips,
                margin_bottom: setup.margin_bottom_twips,
                margin_left: setup.margin_left_twips,
                header_distance: setup.header_distance_twips,
                footer_distance: setup.footer_distance_twips,
                gutter: setup.gutter_twips,
                rtl_gutter: setup.rtl_gutter,
                vertical_align: setup.vertical_align,
                columns: setup.columns.clone(),
                page_borders: setup.page_borders.clone(),
            };
            let selector = match (setup.section_index, setup.anchor_paragraph_id) {
                (Some(sec_idx), _) => SectionScopeSelector::Index(sec_idx),
                (None, Some(pid)) => SectionScopeSelector::Anchor(pid),
                (None, None) => SectionScopeSelector::All,
            };
            apply_set_section_properties(pkg, index, target_part, &spec, selector, alloc)
        }
        TreeDocOp::SetSectionLineNumbering {
            anchor_paragraph_id,
            spec,
        } => apply_set_section_line_numbering(
            pkg,
            index,
            target_part,
            *anchor_paragraph_id,
            spec.as_ref(),
            alloc,
        ),
        TreeDocOp::SetSectionMark {
            paragraph_id,
            break_type,
        } => apply_set_section_mark(pkg, index, target_part, *paragraph_id, *break_type, alloc),
        TreeDocOp::SetSectionPageNumberStart { start } => {
            apply_set_section_page_number_start(pkg, index, target_part, *start, alloc)
        }
        _ => Err(StoreRejection::InvalidOperation(
            "unexpected non-section op in apply_section_op".to_owned(),
        )),
    }
}

pub(super) fn wml_flag_enabled(elem: &OoxmlElement) -> bool {
    elem.wml_attr("val")
        .is_none_or(|v| !matches!(v, "0" | "false" | "off"))
}

pub(super) fn read_even_and_odd_headers(pkg: &OoxmlPackage) -> bool {
    let Some(sid) = settings_part_id(pkg) else {
        return false;
    };
    let Some(part) = pkg.part(&sid) else {
        return false;
    };
    sect_child(&part.root, "evenAndOddHeaders").is_some_and(|e| wml_flag_enabled(e))
}

pub(super) fn sect_hf_rel(
    sect: &OoxmlElement,
    kind: HeaderFooterKind,
    hf_type: HeaderFooterType,
) -> Option<String> {
    let ref_local = kind.ref_local();
    let expected = hf_type.as_wml_str();
    sect.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml(ref_local) && e.wml_attr("type").unwrap_or("default") == expected)
        .and_then(|e| e.attr(&XmlNamespace::Rels, "id"))
        .map(str::to_owned)
}

pub(super) fn read_hf_slot_summary(
    sections: &[Option<Arc<OoxmlElement>>],
    section_index: usize,
    kind: HeaderFooterKind,
    hf_type: HeaderFooterType,
) -> HeaderFooterSlotSummary {
    let own_rid = sections
        .get(section_index)
        .and_then(|s| s.as_deref())
        .and_then(|s| sect_hf_rel(s, kind, hf_type));
    let prev_rid = (0..section_index).rev().find_map(|idx| {
        sections
            .get(idx)
            .and_then(|s| s.as_deref())
            .and_then(|s| sect_hf_rel(s, kind, hf_type))
    });
    match own_rid {
        Some(rid) => {
            if section_index > 0 && prev_rid.as_deref() == Some(rid.as_str()) {
                HeaderFooterSlotSummary {
                    has_own_part: false,
                    linked_to_previous: true,
                    rel_id: Some(rid),
                }
            } else {
                HeaderFooterSlotSummary {
                    has_own_part: true,
                    linked_to_previous: false,
                    rel_id: Some(rid),
                }
            }
        }
        None => HeaderFooterSlotSummary {
            has_own_part: false,
            linked_to_previous: section_index > 0,
            rel_id: if section_index > 0 { prev_rid } else { None },
        },
    }
}

pub(super) fn read_hf_distance_twips(sect: Option<&OoxmlElement>, attr: &str) -> i32 {
    sect.and_then(|s| sect_child(s, "pgMar"))
        .and_then(|m| m.wml_attr(attr))
        .and_then(|raw| parse_i32_bytes(raw.as_bytes()))
        .filter(|v| (0..=MAX_TWIPS_SIGNED).contains(v))
        .unwrap_or(DEFAULT_HF_MARGIN_TWIPS)
}

/// Reads header/footer options, edge distances, and per-slot states for `section_index`.
#[must_use]
pub fn read_section_hf_state(
    pkg: &OoxmlPackage,
    section_index: usize,
) -> SectionHeaderFooterSummary {
    let even_and_odd_headers = read_even_and_odd_headers(pkg);
    let main_part = pkg.main_part();
    let mut sections: Vec<Option<Arc<OoxmlElement>>> = collect_mid_body_section_owners(main_part)
        .into_iter()
        .map(|(_, s)| Some(s))
        .collect();
    if let Ok(body) = find_body(main_part) {
        sections.push(body_sect_pr(body).cloned());
    }
    let section_count = sections.len();
    if section_index >= section_count {
        return SectionHeaderFooterSummary {
            section_index,
            section_count,
            different_first_page: false,
            even_and_odd_headers,
            header_distance_twips: DEFAULT_HF_MARGIN_TWIPS,
            footer_distance_twips: DEFAULT_HF_MARGIN_TWIPS,
            ..SectionHeaderFooterSummary::default()
        };
    }
    let sect = sections[section_index].as_deref();
    let different_first_page = sect
        .and_then(|s| sect_child(s, "titlePg"))
        .is_some_and(|e| wml_flag_enabled(e));
    SectionHeaderFooterSummary {
        section_index,
        section_count,
        different_first_page,
        even_and_odd_headers,
        header_distance_twips: read_hf_distance_twips(sect, "header"),
        footer_distance_twips: read_hf_distance_twips(sect, "footer"),
        header_default: read_hf_slot_summary(
            &sections,
            section_index,
            HeaderFooterKind::Header,
            HeaderFooterType::Default,
        ),
        header_first: read_hf_slot_summary(
            &sections,
            section_index,
            HeaderFooterKind::Header,
            HeaderFooterType::First,
        ),
        header_even: read_hf_slot_summary(
            &sections,
            section_index,
            HeaderFooterKind::Header,
            HeaderFooterType::Even,
        ),
        footer_default: read_hf_slot_summary(
            &sections,
            section_index,
            HeaderFooterKind::Footer,
            HeaderFooterType::Default,
        ),
        footer_first: read_hf_slot_summary(
            &sections,
            section_index,
            HeaderFooterKind::Footer,
            HeaderFooterType::First,
        ),
        footer_even: read_hf_slot_summary(
            &sections,
            section_index,
            HeaderFooterKind::Footer,
            HeaderFooterType::Even,
        ),
    }
}

pub(super) fn parse_ln_num_type_elem(elem: &OoxmlElement) -> LineNumberingSpec {
    let count_by = elem
        .wml_attr("countBy")
        .and_then(|s| parse_i32_bytes(s.as_bytes()))
        .map_or(LineNumberingSpec::MIN_COUNT_BY, |v| {
            v.clamp(
                i32::from(LineNumberingSpec::MIN_COUNT_BY),
                i32::from(LineNumberingSpec::MAX_COUNT_BY),
            ) as u16
        });
    let start = elem
        .wml_attr("start")
        .and_then(|s| parse_i32_bytes(s.as_bytes()))
        .map_or(LineNumberingSpec::MIN_START, |v| {
            v.clamp(
                LineNumberingSpec::MIN_START as i32,
                LineNumberingSpec::MAX_START as i32,
            ) as u32
        });
    let distance_twips = elem
        .wml_attr("distance")
        .and_then(|s| parse_i32_bytes(s.as_bytes()))
        .map(|v| v.clamp(0, LineNumberingSpec::MAX_DISTANCE_TWIPS));
    let restart = elem
        .wml_attr("restart")
        .and_then(LineNumberRestart::from_wml_str)
        .unwrap_or_default();
    LineNumberingSpec {
        count_by,
        start,
        distance_twips,
        restart,
    }
}

/// Reads `<w:lnNumType>` from the governing section for `anchor_paragraph_id` (or first section when `None`).
#[must_use]
pub fn read_section_line_numbering(
    pkg: &OoxmlPackage,
    anchor_paragraph_id: Option<NodeId>,
) -> Option<LineNumberingSpec> {
    let main_part = pkg.main_part();
    let body = find_body(main_part).ok()?;
    let sect = match anchor_paragraph_id {
        Some(pid) => find_governing_section_owner(main_part, pid)
            .map(|(_, s)| s)
            .or_else(|| body_sect_pr(body).cloned())?,
        None => collect_mid_body_section_owners(main_part)
            .into_iter()
            .next()
            .map(|(_, s)| s)
            .or_else(|| body_sect_pr(body).cloned())?,
    };
    let ln = sect_child(&sect, "lnNumType")?;
    Some(parse_ln_num_type_elem(ln))
}

/// Reads `<w:pgNumType w:start="..."/>` from the document's first section if present.
#[must_use]
pub fn read_first_section_page_number_start(pkg: &OoxmlPackage) -> Option<u32> {
    let main_part = pkg.main_part();
    let body = find_body(main_part).ok()?;
    let sect = collect_mid_body_section_owners(main_part)
        .into_iter()
        .next()
        .map(|(_, s)| s)
        .or_else(|| body_sect_pr(body).cloned())?;
    let pg = sect_child(&sect, "pgNumType")?;
    pg.wml_attr("start")?
        .trim()
        .parse::<u32>()
        .ok()
        .filter(|&n| n >= 1)
}

pub(super) fn first_para_in_subtree(elem: &OoxmlElement) -> Option<NodeId> {
    if elem.kind == NodeKind::Paragraph {
        return Some(elem.id);
    }
    if elem.kind == NodeKind::Drawing || elem.is_wml("txbxContent") {
        return None;
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(pid) = first_para_in_subtree(ce)
        {
            return Some(pid);
        }
    }
    None
}

/// Resolves an anchor paragraph inside `section_index` (or `None` when targeting the sole section).
pub fn section_anchor_paragraph(
    pkg: &OoxmlPackage,
    section_index: usize,
) -> Result<Option<NodeId>, StoreRejection> {
    let main_part = pkg.main_part();
    let body = find_body(main_part)?;
    let mids = collect_mid_body_section_owners(main_part);
    if section_index > mids.len() {
        return Err(StoreRejection::OutOfBounds);
    }
    if mids.is_empty() {
        return Ok(None);
    }
    if let Some((owner_id, _)) = mids.get(section_index) {
        return Ok(Some(*owner_id));
    }
    let last_owner_id = mids[mids.len() - 1].0;
    let mut seen_last = false;
    for child in &body.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if !seen_last {
            if ce.id == last_owner_id || elem_contains_id(ce, last_owner_id) {
                seen_last = true;
            }
            continue;
        }
        if let Some(pid) = first_para_in_subtree(ce) {
            return Ok(Some(pid));
        }
    }
    Ok(None)
}

pub(super) fn elem_contains_id(elem: &OoxmlElement, target: NodeId) -> bool {
    if elem.id == target {
        return true;
    }
    elem.children.iter().any(|c| {
        c.as_element()
            .is_some_and(|ce| elem_contains_id(ce, target))
    })
}
