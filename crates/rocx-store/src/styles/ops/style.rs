use super::{
    Arc, HashSet, MAX_CYCLE_CHECK_STEPS, NodeId, NodeIdAllocator, OoxmlElement, OoxmlNode,
    OoxmlPackage, OoxmlPart, OoxmlProperty, PartId, StoreRejection, StyleKind, StyleNumPr,
    StyleOpSummary, StylePPrPatchRef, StylePatch, TableBorderEdge, TableCellVerticalAlignment,
    TableStylePatch, WmlBuilder, XmlNamespace, build_borders_container, build_num_pr,
    build_paragraph_borders_container, build_tabs_container, ensure_part, find_style_elem,
    find_wml_child, map_store_err, normalize_hex_fill, push_unique_part, remove_style_shortcut,
    rename_style_shortcut, set_or_clear_shd_child, set_or_clear_wml_flag_child,
    set_or_clear_wml_val_child, sort_property_children, style_kind_of, styles_part_id,
    subtree_has_revision_markup, update_simple_container, upsert_wml_attr,
    validate_frame_pr_property, validate_non_empty_xml, validate_paragraph_borders,
    validate_simple_properties, validate_tab_stops, validate_table_borders,
};

pub(super) fn validate_based_on_no_cycle(
    part: &OoxmlPart,
    target_id: &str,
    target_kind: StyleKind,
    candidate_base: &str,
) -> Result<(), StoreRejection> {
    if candidate_base == target_id {
        return Err(StoreRejection::CircularStyleBase);
    }
    let base_elem = find_style_elem(part, candidate_base).ok_or_else(|| {
        StoreRejection::InvalidArgs(format!("based_on style `{candidate_base}` does not exist"))
    })?;
    if style_kind_of(base_elem) != target_kind {
        return Err(StoreRejection::InvalidArgs(format!(
            "based_on style `{candidate_base}` has mismatched kind"
        )));
    }

    let mut visited = HashSet::new();
    let mut cur = Some(candidate_base.to_owned());
    for _ in 0..MAX_CYCLE_CHECK_STEPS {
        let Some(id) = cur else {
            return Ok(());
        };
        if id == target_id {
            return Err(StoreRejection::CircularStyleBase);
        }
        if !visited.insert(id.clone()) {
            return Ok(());
        }
        cur = find_style_elem(part, &id)
            .and_then(|e| find_wml_child(e, "basedOn"))
            .and_then(|b| b.wml_attr("val"))
            .map(str::to_owned);
    }
    Err(StoreRejection::CircularStyleBase)
}

pub(super) fn validate_style_patch(patch: &StylePatch) -> Result<(), StoreRejection> {
    if let Some(name) = &patch.name {
        validate_non_empty_xml("style name", name)?;
    }
    if let Some(Some(base)) = &patch.based_on {
        validate_non_empty_xml("based_on", base)?;
    }
    if let Some(Some(next)) = &patch.next {
        validate_non_empty_xml("next", next)?;
    }
    if let Some(Some(link)) = &patch.link {
        validate_non_empty_xml("link", link)?;
    }
    if let Some(p_pr) = &patch.p_pr {
        validate_simple_properties(p_pr, "pPr")?;
        for prop in p_pr {
            validate_frame_pr_property(prop)?;
        }
    }
    if let Some(r_pr) = &patch.r_pr {
        validate_simple_properties(r_pr, "rPr")?;
    }
    if let Some(edges) = &patch.p_borders {
        validate_paragraph_borders(edges)?;
    }
    if let Some(stops) = &patch.p_tabs {
        validate_tab_stops(stops)?;
    }
    if let Some(Some(num_pr)) = &patch.p_num_pr {
        validate_style_num_pr(num_pr)?;
    }
    Ok(())
}

pub(super) fn validate_style_num_pr(num_pr: &StyleNumPr) -> Result<(), StoreRejection> {
    validate_non_empty_xml("numId", &num_pr.num_id)?;
    if !num_pr.num_id.chars().all(|c| c.is_ascii_digit()) {
        return Err(StoreRejection::InvalidArgs(format!(
            "invalid style numId `{}`: expected numeric string",
            num_pr.num_id
        )));
    }
    if num_pr.ilvl > 8 {
        return Err(StoreRejection::InvalidArgs(format!(
            "style numPr ilvl {} out of bounds (0..=8)",
            num_pr.ilvl
        )));
    }
    Ok(())
}

pub(super) fn apply_ppr_patch_to_style(
    children: &mut Vec<OoxmlNode>,
    patches: &StylePPrPatchRef<'_>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    if patches.p_pr.is_none()
        && patches.p_borders.is_none()
        && patches.p_tabs.is_none()
        && patches.p_num_pr.is_none()
        && patches.redact.is_none()
    {
        return;
    }
    let existing_ppr = children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("pPr"))
        .cloned()
        .map(|ppr| {
            if patches.redact.is_some() {
                let filtered: Vec<OoxmlNode> = ppr
                    .children
                    .iter()
                    .filter(|n| {
                        n.as_element()
                            .is_none_or(|e| !crate::styles::model::is_rocx_redact_elem(e))
                    })
                    .cloned()
                    .collect();
                ppr.with_children(filtered)
            } else {
                ppr
            }
        });
    children.retain(|n| n.as_element().is_none_or(|e| !e.is_wml("pPr")));

    let mut managed_complex = Vec::new();
    let mut extra_complex = Vec::new();
    if let Some(edges) = patches.p_borders {
        managed_complex.push("pBdr");
        if !edges.is_empty() {
            extra_complex.push(OoxmlNode::Element(build_paragraph_borders_container(
                edges, builder, alloc,
            )));
        }
    }
    if let Some(stops) = patches.p_tabs {
        managed_complex.push("tabs");
        if let Some(tabs_elem) = build_tabs_container(stops, &[], builder, alloc) {
            extra_complex.push(OoxmlNode::Element(tabs_elem));
        }
    }
    if let Some(opt_num) = patches.p_num_pr {
        managed_complex.push("numPr");
        if let Some(num) = opt_num {
            extra_complex.push(OoxmlNode::Element(build_num_pr(
                num.ilvl,
                &num.num_id,
                builder,
                alloc,
            )));
        }
    }
    if let Some(Some(redact_val)) = patches.redact {
        extra_complex.push(OoxmlNode::Element(
            super::style_element_def::build_rocx_redact_elem(
                redact_val,
                patches.rocx_prefix,
                alloc,
            ),
        ));
    }

    if let Some(updated_ppr) = update_simple_container(
        "pPr",
        existing_ppr.as_ref(),
        patches.p_pr,
        &managed_complex,
        extra_complex,
        builder,
        alloc,
    ) {
        children.push(OoxmlNode::Element(updated_ppr));
    }
}

pub(super) fn apply_rpr_patch_to_container(
    children: &mut Vec<OoxmlNode>,
    r_pr_patch: Option<&[OoxmlProperty]>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    let Some(props) = r_pr_patch else {
        return;
    };
    let existing_rpr = children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("rPr"))
        .cloned();
    children.retain(|n| n.as_element().is_none_or(|e| !e.is_wml("rPr")));
    if let Some(updated_rpr) = update_simple_container(
        "rPr",
        existing_rpr.as_ref(),
        Some(props),
        &[],
        Vec::new(),
        builder,
        alloc,
    ) {
        children.push(OoxmlNode::Element(updated_rpr));
    }
}

pub(super) fn apply_style_metadata_patch(
    children: &mut Vec<OoxmlNode>,
    patch: &StylePatch,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    if let Some(name) = &patch.name {
        set_or_clear_wml_val_child(children, "name", Some(name.as_str()), builder, alloc);
    }
    if let Some(base_opt) = &patch.based_on {
        set_or_clear_wml_val_child(children, "basedOn", base_opt.as_deref(), builder, alloc);
    }
    if let Some(next_opt) = &patch.next {
        set_or_clear_wml_val_child(children, "next", next_opt.as_deref(), builder, alloc);
    }
    if let Some(link_opt) = &patch.link {
        set_or_clear_wml_val_child(children, "link", link_opt.as_deref(), builder, alloc);
    }
    if let Some(prio_opt) = patch.ui_priority {
        let s = prio_opt.map(|v| v.to_string());
        set_or_clear_wml_val_child(children, "uiPriority", s.as_deref(), builder, alloc);
    }
    if let Some(q) = patch.quick_style {
        set_or_clear_wml_flag_child(children, "qFormat", q, builder, alloc);
    }
    if let Some(s) = patch.semi_hidden {
        set_or_clear_wml_flag_child(children, "semiHidden", s, builder, alloc);
    }
    if let Some(u) = patch.unhide_when_used {
        set_or_clear_wml_flag_child(children, "unhideWhenUsed", u, builder, alloc);
    }
}

pub(super) fn replace_style_in_part(
    part: &OoxmlPart,
    style_id: &str,
    replacement: Option<Arc<OoxmlElement>>,
) -> OoxmlPart {
    let mut next_children = Vec::with_capacity(part.root.children.len());
    for child in &part.root.children {
        if let Some(elem) = child.as_element()
            && elem.is_wml("style")
            && elem.wml_attr("styleId") == Some(style_id)
        {
            if let Some(ref rep) = replacement {
                next_children.push(OoxmlNode::Element(Arc::clone(rep)));
            }
            continue;
        }
        next_children.push(child.clone());
    }
    OoxmlPart {
        part_id: part.part_id.clone(),
        content_type: part.content_type.clone(),
        root: part.root.with_children(next_children),
    }
}

pub(super) fn apply_modify_style(
    pkg: &mut OoxmlPackage,
    style_id: &str,
    patch: StylePatch,
) -> Result<StyleOpSummary, StoreRejection> {
    validate_non_empty_xml("style_id", style_id)?;
    validate_style_patch(&patch)?;

    let styles_id = styles_part_id(pkg).ok_or(StoreRejection::NodeNotFound)?;
    let part = pkg
        .part(&styles_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let style_elem = find_style_elem(&part, style_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();

    if subtree_has_revision_markup(&style_elem) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    if let Some(Some(base_id)) = &patch.based_on {
        validate_based_on_no_cycle(&part, style_id, style_kind_of(&style_elem), base_id)?;
    }
    if matches!(patch.redact, Some(Some(_))) && style_kind_of(&style_elem) != StyleKind::Paragraph {
        return Err(StoreRejection::InvalidArgs(
            "style `redact` flag is only supported on paragraph styles".to_owned(),
        ));
    }

    let mut alloc = NodeIdAllocator::from_part(&part);
    let builder = WmlBuilder::for_part(&part);
    let prefixes = crate::ops::formatting::resolve_typography_prefixes(&part.root);
    let mut children = style_elem.children.to_vec();

    apply_style_metadata_patch(&mut children, &patch, &builder, &mut alloc);
    apply_ppr_patch_to_style(
        &mut children,
        &StylePPrPatchRef {
            p_pr: patch.p_pr.as_deref(),
            p_borders: patch.p_borders.as_deref(),
            p_tabs: patch.p_tabs.as_deref(),
            p_num_pr: patch.p_num_pr.as_ref().map(|o| o.as_ref()),
            redact: patch.redact,
            rocx_prefix: &prefixes.rocx,
        },
        &builder,
        &mut alloc,
    );
    apply_rpr_patch_to_container(&mut children, patch.r_pr.as_deref(), &builder, &mut alloc);

    let sorted = sort_property_children("style", children);
    let updated_style = style_elem.with_children(sorted);
    let dirty_id = updated_style.id;
    let updated_part = replace_style_in_part(&part, style_id, Some(updated_style));
    let updated_part = if matches!(patch.redact, Some(Some(_))) {
        crate::ops::formatting::ensure_root_typography_namespaces(
            updated_part,
            &prefixes,
            false,
            true,
        )
    } else {
        updated_part
    };
    let updated_part = if let Some(typo) = &patch.typography {
        crate::ops::formatting::apply_style_typography(updated_part, style_id, typo, &mut alloc)?
    } else {
        updated_part
    };
    ensure_part(pkg, updated_part).map_err(map_store_err)?;

    Ok(StyleOpSummary {
        dirty_nodes: vec![dirty_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![styles_id],
    })
}

pub(super) fn is_protected_built_in_style(elem: &OoxmlElement, style_id: &str) -> bool {
    if style_id == "Normal" {
        return true;
    }
    let is_default = elem
        .wml_attr("default")
        .is_some_and(|v| !matches!(v, "0" | "false" | "off"));
    let is_custom = elem
        .wml_attr("customStyle")
        .is_some_and(|v| !matches!(v, "0" | "false" | "off"));
    is_default && !is_custom
}

pub(super) fn reparent_styles_on_delete(
    part: &OoxmlPart,
    deleted_id: &str,
    grandparent: Option<&str>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> (OoxmlPart, Vec<NodeId>) {
    let mut dirty = Vec::new();
    let mut next_children = Vec::with_capacity(part.root.children.len());

    for child in &part.root.children {
        let Some(elem) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if !elem.is_wml("style") {
            next_children.push(child.clone());
            continue;
        }
        if elem.wml_attr("styleId") == Some(deleted_id) {
            continue;
        }

        let own_id = elem.wml_attr("styleId");
        let mut style_children = elem.children.to_vec();
        let mut changed = false;

        if find_wml_child(elem, "basedOn").and_then(|b| b.wml_attr("val")) == Some(deleted_id) {
            let effective_gp = grandparent.filter(|gp| Some(*gp) != own_id);
            set_or_clear_wml_val_child(
                &mut style_children,
                "basedOn",
                effective_gp,
                builder,
                alloc,
            );
            changed = true;
        }
        if find_wml_child(elem, "next").and_then(|n| n.wml_attr("val")) == Some(deleted_id) {
            set_or_clear_wml_val_child(&mut style_children, "next", None, builder, alloc);
            changed = true;
        }
        if find_wml_child(elem, "link").and_then(|l| l.wml_attr("val")) == Some(deleted_id) {
            set_or_clear_wml_val_child(&mut style_children, "link", None, builder, alloc);
            changed = true;
        }

        if changed {
            dirty.push(elem.id);
            let sorted = sort_property_children("style", style_children);
            next_children.push(OoxmlNode::Element(elem.with_children(sorted)));
        } else {
            next_children.push(child.clone());
        }
    }

    (
        OoxmlPart {
            part_id: part.part_id.clone(),
            content_type: part.content_type.clone(),
            root: part.root.with_children(next_children),
        },
        dirty,
    )
}

pub(super) fn apply_delete_style(
    pkg: &mut OoxmlPackage,
    style_id: &str,
) -> Result<StyleOpSummary, StoreRejection> {
    validate_non_empty_xml("style_id", style_id)?;
    let styles_id = styles_part_id(pkg).ok_or(StoreRejection::NodeNotFound)?;
    let part = pkg
        .part(&styles_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let style_elem = find_style_elem(&part, style_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();

    if is_protected_built_in_style(&style_elem, style_id) {
        return Err(StoreRejection::BuiltInStyleProtected);
    }
    if subtree_has_revision_markup(&style_elem) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }

    let grandparent = find_wml_child(&style_elem, "basedOn")
        .and_then(|b| b.wml_attr("val"))
        .map(str::to_owned);
    let deleted_id = style_elem.id;
    let mut alloc = NodeIdAllocator::from_part(&part);
    let builder = WmlBuilder::for_part(&part);

    let (updated_part, dirty_nodes) = reparent_styles_on_delete(
        &part,
        style_id,
        grandparent.as_deref(),
        &builder,
        &mut alloc,
    );
    ensure_part(pkg, updated_part).map_err(map_store_err)?;
    let mut touched_parts = vec![styles_id];
    for pid in remove_style_shortcut(pkg, style_id)? {
        push_unique_part(&mut touched_parts, pid);
    }

    Ok(StyleOpSummary {
        dirty_nodes,
        created_nodes: Vec::new(),
        deleted_nodes: vec![deleted_id],
        touched_parts,
    })
}

pub(super) fn rekey_style_refs_in_styles_part(
    part: &OoxmlPart,
    old_id: &str,
    new_name: &str,
    new_id: Option<&str>,
) -> (OoxmlPart, Vec<NodeId>) {
    let mut alloc = NodeIdAllocator::from_part(part);
    let builder = WmlBuilder::for_part(part);
    let mut dirty = Vec::new();
    let mut next_children = Vec::with_capacity(part.root.children.len());

    for child in &part.root.children {
        let Some(elem) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if !elem.is_wml("style") {
            next_children.push(child.clone());
            continue;
        }
        let is_target = elem.wml_attr("styleId") == Some(old_id);
        let mut style_children = elem.children.to_vec();
        let mut changed = false;

        if is_target {
            set_or_clear_wml_val_child(
                &mut style_children,
                "name",
                Some(new_name),
                &builder,
                &mut alloc,
            );
            changed = true;
        }
        if let Some(nid) = new_id {
            for tag in ["basedOn", "next", "link"] {
                if find_wml_child(elem, tag).and_then(|c| c.wml_attr("val")) == Some(old_id) {
                    set_or_clear_wml_val_child(
                        &mut style_children,
                        tag,
                        Some(nid),
                        &builder,
                        &mut alloc,
                    );
                    changed = true;
                }
            }
        }

        let next_attrs = if is_target && let Some(nid) = new_id {
            changed = true;
            upsert_wml_attr(&elem.attributes, "styleId", nid.to_owned(), &builder)
        } else {
            elem.attributes.to_vec()
        };

        if changed {
            dirty.push(elem.id);
            let sorted = sort_property_children("style", style_children);
            let updated = builder
                .with_updated_attrs(elem, next_attrs, None)
                .with_children(sorted);
            next_children.push(OoxmlNode::Element(updated));
        } else {
            next_children.push(child.clone());
        }
    }

    (
        OoxmlPart {
            part_id: part.part_id.clone(),
            content_type: part.content_type.clone(),
            root: part.root.with_children(next_children),
        },
        dirty,
    )
}

pub(super) fn is_revision_history_container(elem: &OoxmlElement) -> bool {
    elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "pPrChange"
                | "rPrChange"
                | "tblPrChange"
                | "tblPrExChange"
                | "trPrChange"
                | "tcPrChange"
        )
}

pub(super) fn rekey_style_refs_in_element(
    elem: &Arc<OoxmlElement>,
    old_id: &str,
    new_id: &str,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Option<Arc<OoxmlElement>> {
    if is_revision_history_container(elem) {
        return None;
    }
    if elem.namespace == XmlNamespace::Wml
        && matches!(elem.local_name.as_ref(), "pStyle" | "rStyle" | "tblStyle")
        && elem.wml_attr("val") == Some(old_id)
    {
        let attrs = upsert_wml_attr(&elem.attributes, "val", new_id.to_owned(), builder);
        return Some(builder.with_updated_attrs(elem, attrs, Some(alloc.alloc())));
    }

    let mut any_changed = false;
    let mut next_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        match child {
            OoxmlNode::Element(ce) => {
                if let Some(updated_child) =
                    rekey_style_refs_in_element(ce, old_id, new_id, builder, alloc)
                {
                    any_changed = true;
                    next_children.push(OoxmlNode::Element(updated_child));
                } else {
                    next_children.push(child.clone());
                }
            }
            OoxmlNode::Text(_) => next_children.push(child.clone()),
        }
    }
    any_changed.then(|| elem.with_children(next_children))
}

pub(super) fn apply_rename_style(
    pkg: &mut OoxmlPackage,
    style_id: &str,
    new_name: &str,
    new_style_id: Option<&str>,
) -> Result<StyleOpSummary, StoreRejection> {
    validate_non_empty_xml("style_id", style_id)?;
    validate_non_empty_xml("new_name", new_name)?;

    let effective_new_id = match new_style_id {
        Some(nid) => {
            validate_non_empty_xml("new_style_id", nid)?;
            (nid != style_id).then_some(nid)
        }
        None => None,
    };

    let styles_id = styles_part_id(pkg).ok_or(StoreRejection::NodeNotFound)?;
    let part = pkg
        .part(&styles_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let style_elem = find_style_elem(&part, style_id).ok_or(StoreRejection::NodeNotFound)?;
    if subtree_has_revision_markup(style_elem) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    if let Some(nid) = effective_new_id
        && find_style_elem(&part, nid).is_some()
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "target style_id `{nid}` already exists"
        )));
    }

    let (updated_styles, mut dirty_nodes) =
        rekey_style_refs_in_styles_part(&part, style_id, new_name, effective_new_id);
    ensure_part(pkg, updated_styles).map_err(map_store_err)?;
    let mut touched_parts = vec![styles_id.clone()];

    if let Some(nid) = effective_new_id {
        let candidate_ids: Vec<PartId> = pkg
            .parts()
            .iter()
            .filter(|(pid, p)| *pid != &styles_id && p.root.namespace == XmlNamespace::Wml)
            .map(|(pid, _)| pid.clone())
            .collect();
        for pid in candidate_ids {
            let Some(story_part) = pkg.part(&pid).cloned() else {
                continue;
            };
            let mut alloc = NodeIdAllocator::from_part(&story_part);
            let builder = WmlBuilder::for_part(&story_part);
            if let Some(updated_root) =
                rekey_style_refs_in_element(&story_part.root, style_id, nid, &builder, &mut alloc)
            {
                dirty_nodes.push(updated_root.id);
                let updated_part = OoxmlPart {
                    part_id: story_part.part_id.clone(),
                    content_type: story_part.content_type.clone(),
                    root: updated_root,
                };
                ensure_part(pkg, updated_part).map_err(map_store_err)?;
                push_unique_part(&mut touched_parts, pid);
            }
        }
        for pid in rename_style_shortcut(pkg, style_id, nid)? {
            push_unique_part(&mut touched_parts, pid);
        }
    }

    Ok(StyleOpSummary {
        dirty_nodes,
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

pub(super) fn validate_table_style_patch(patch: &TableStylePatch) -> Result<(), StoreRejection> {
    if patch.remove_region && patch.region.is_none() {
        return Err(StoreRejection::InvalidArgs(
            "remove_region requires region = Some(...)".to_owned(),
        ));
    }
    if patch.region.is_some() && (patch.row_band_size.is_some() || patch.col_band_size.is_some()) {
        return Err(StoreRejection::InvalidArgs(
            "row_band_size and col_band_size only apply to the base table style (region = None)"
                .to_owned(),
        ));
    }
    if let Some(borders) = &patch.tbl_borders {
        validate_table_borders(borders, false)?;
    }
    if let Some(borders) = &patch.tc_borders {
        validate_table_borders(borders, true)?;
    }
    if let Some(Some(hex)) = &patch.cell_fill_hex {
        normalize_hex_fill(hex)?;
    }
    if let Some(Some(hex)) = &patch.tbl_fill_hex {
        normalize_hex_fill(hex)?;
    }
    if let Some(props) = &patch.p_pr {
        validate_simple_properties(props, "pPr")?;
    }
    if let Some(props) = &patch.r_pr {
        validate_simple_properties(props, "rPr")?;
    }
    if let Some(props) = &patch.tbl_pr {
        validate_simple_properties(props, "tblPr")?;
    }
    if let Some(props) = &patch.tr_pr {
        validate_simple_properties(props, "trPr")?;
    }
    if let Some(props) = &patch.tc_pr {
        validate_simple_properties(props, "tcPr")?;
    }
    Ok(())
}

pub(super) fn apply_tbl_pr_patch(
    children: &mut Vec<OoxmlNode>,
    patch: &TableStylePatch,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<(), StoreRejection> {
    if patch.tbl_pr.is_none()
        && patch.tbl_borders.is_none()
        && patch.tbl_fill_hex.is_none()
        && patch.row_band_size.is_none()
        && patch.col_band_size.is_none()
    {
        return Ok(());
    }
    let existing = children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("tblPr"))
        .cloned();
    children.retain(|n| n.as_element().is_none_or(|e| !e.is_wml("tblPr")));

    let mut managed = Vec::new();
    let mut extra = Vec::new();
    if let Some(borders) = &patch.tbl_borders {
        managed.push("tblBorders");
        if !borders.is_empty() {
            extra.push(OoxmlNode::Element(build_borders_container(
                "tblBorders",
                borders,
                &TableBorderEdge::TBL_ORDER,
                builder,
                alloc,
            )));
        }
    }
    if let Some(fill_opt) = &patch.tbl_fill_hex {
        managed.push("shd");
        let norm = fill_opt.as_deref().map(normalize_hex_fill).transpose()?;
        let prev_shd = existing.as_ref().and_then(|e| find_wml_child(e, "shd"));
        set_or_clear_shd_child(&mut extra, prev_shd, &norm, builder, alloc);
    }
    if let Some(rband) = patch.row_band_size {
        managed.push("tblStyleRowBandSize");
        let s = rband.map(|v| v.to_string());
        set_or_clear_wml_val_child(
            &mut extra,
            "tblStyleRowBandSize",
            s.as_deref(),
            builder,
            alloc,
        );
    }
    if let Some(cband) = patch.col_band_size {
        managed.push("tblStyleColBandSize");
        let s = cband.map(|v| v.to_string());
        set_or_clear_wml_val_child(
            &mut extra,
            "tblStyleColBandSize",
            s.as_deref(),
            builder,
            alloc,
        );
    }

    if let Some(updated) = update_simple_container(
        "tblPr",
        existing.as_ref(),
        patch.tbl_pr.as_deref(),
        &managed,
        extra,
        builder,
        alloc,
    ) {
        children.push(OoxmlNode::Element(updated));
    }
    Ok(())
}

pub(super) fn apply_tc_pr_patch(
    children: &mut Vec<OoxmlNode>,
    patch: &TableStylePatch,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<(), StoreRejection> {
    if patch.tc_pr.is_none()
        && patch.tc_borders.is_none()
        && patch.cell_fill_hex.is_none()
        && patch.cell_vertical_align.is_none()
    {
        return Ok(());
    }
    let existing = children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("tcPr"))
        .cloned();
    children.retain(|n| n.as_element().is_none_or(|e| !e.is_wml("tcPr")));

    let mut managed = Vec::new();
    let mut extra = Vec::new();
    if let Some(borders) = &patch.tc_borders {
        managed.push("tcBorders");
        if !borders.is_empty() {
            extra.push(OoxmlNode::Element(build_borders_container(
                "tcBorders",
                borders,
                &TableBorderEdge::TC_ORDER,
                builder,
                alloc,
            )));
        }
    }
    if let Some(fill_opt) = &patch.cell_fill_hex {
        managed.push("shd");
        let norm = fill_opt.as_deref().map(normalize_hex_fill).transpose()?;
        let prev_shd = existing.as_ref().and_then(|e| find_wml_child(e, "shd"));
        set_or_clear_shd_child(&mut extra, prev_shd, &norm, builder, alloc);
    }
    if let Some(valign_opt) = patch.cell_vertical_align {
        managed.push("vAlign");
        let v = valign_opt.map(TableCellVerticalAlignment::as_wml_str);
        set_or_clear_wml_val_child(&mut extra, "vAlign", v, builder, alloc);
    }

    if let Some(updated) = update_simple_container(
        "tcPr",
        existing.as_ref(),
        patch.tc_pr.as_deref(),
        &managed,
        extra,
        builder,
        alloc,
    ) {
        children.push(OoxmlNode::Element(updated));
    }
    Ok(())
}

pub(super) fn apply_tr_pr_patch(
    children: &mut Vec<OoxmlNode>,
    tr_pr_patch: Option<&[OoxmlProperty]>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    let Some(props) = tr_pr_patch else {
        return;
    };
    let existing = children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("trPr"))
        .cloned();
    children.retain(|n| n.as_element().is_none_or(|e| !e.is_wml("trPr")));
    if let Some(updated) = update_simple_container(
        "trPr",
        existing.as_ref(),
        Some(props),
        &[],
        Vec::new(),
        builder,
        alloc,
    ) {
        children.push(OoxmlNode::Element(updated));
    }
}
