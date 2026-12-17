use super::{
    AppliedOpSummary, Arc, DEFAULT_AUDIO_POSTER_HEIGHT_EMU, DEFAULT_AUDIO_POSTER_WIDTH_EMU,
    DEFAULT_ONLINE_MEDIA_HEIGHT_EMU, DEFAULT_ONLINE_MEDIA_WIDTH_EMU,
    DEFAULT_VIDEO_POSTER_HEIGHT_EMU, DEFAULT_VIDEO_POSTER_WIDTH_EMU, DrawingAnchorSpec,
    EmbeddedMediaSpec, EmbeddedObjectKind, EmbeddedObjectSummary, ImpactClass, InlineInsertOptions,
    MediaExtMeta, MediaPosterImage, NodeId, NodeIdAllocator, NodeKind, OLE_OFFICE_NS,
    OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, PartId, PartIndex,
    PicturePartsArgs, PreparedMediaPayload, REL_TYPE_AUDIO, REL_TYPE_HYPERLINK, REL_TYPE_IMAGE,
    REL_TYPE_VIDEO, ROCX_EXT_NS, RelsAttrBuilder, StoreRejection, TargetMode, UpdateTarget,
    WmlBuilder, XmlNamespace, add_relationship, allocate_media_part_id, allocate_numbered_part_id,
    allocate_unique_doc_pr_id, ancestor_sdt_lock, attach_hlink_click_to_doc_pr,
    attach_media_ext_to_blip, build_anchor_container, build_doc_pr, build_graphic_subtree,
    check_raw_memory_budget, collect_drawing_rel_ids, collect_subtree_ids, commit_part_to_package,
    drawing_has_media_marker, ensure_drawing_ns_bindings, ensure_ns_bindings_if_absent,
    ensure_raw_part, find_descendant, find_element_indexed, gc_removed_drawing_rel,
    has_revision_ancestor, insert_inline_nodes_at_offset, is_rpr, is_run_like, map_store_err,
    poster_backdrop_svg, push_unique_part, relative_media_target, rels_part_for,
    replace_element_in_part, require_paragraph_editable, rocx_ext_elem, sanitize_online_media_url,
    subtree_has_revision_markup, unprefixed_attr, url_host_label, validate_emu_dimensions,
    validate_image_payload, validate_media_filename_and_bytes, validate_optional_label,
    validate_position_spec, validate_wrap_spec, wp_elem,
};

pub(super) fn build_media_drawing_node(
    part: &OoxmlPart,
    poster_rid: &str,
    link_rid: Option<&str>,
    meta: &MediaExtMeta<'_>,
    dims: (i64, i64),
    anchor: Option<&DrawingAnchorSpec>,
    alloc: &mut NodeIdAllocator,
) -> (NodeId, Arc<OoxmlElement>) {
    let (width_emu, height_emu) = dims;
    let builder = WmlBuilder::for_part(part);
    let rels_builder = RelsAttrBuilder::for_part(part);
    let doc_pr_id = allocate_unique_doc_pr_id(part);
    let extent = wp_elem(
        alloc,
        NodeKind::DrawingExtent,
        "extent",
        vec![
            unprefixed_attr("cx", width_emu.to_string()),
            unprefixed_attr("cy", height_emu.to_string()),
        ],
        Vec::new(),
    );
    let mut doc_pr = build_doc_pr(doc_pr_id, meta.label, Some(meta.label), alloc);
    if let Some(lrid) = link_rid {
        doc_pr = attach_hlink_click_to_doc_pr(doc_pr, lrid, &rels_builder, alloc);
    }
    let graphic = build_graphic_subtree(
        &PicturePartsArgs {
            doc_pr_id,
            name: meta.label,
            alt_text: Some(meta.label),
            width_emu,
            height_emu,
            rel_id: poster_rid,
            rels_builder: &rels_builder,
        },
        alloc,
    );
    let graphic_with_media = attach_media_ext_to_blip(&graphic, meta, &rels_builder, alloc);

    let container = match anchor {
        Some(spec) => {
            build_anchor_container(spec, extent, None, doc_pr, None, graphic_with_media, alloc)
        }
        None => wp_elem(
            alloc,
            NodeKind::InlineDrawing,
            "inline",
            vec![
                unprefixed_attr("distT", "0"),
                unprefixed_attr("distB", "0"),
                unprefixed_attr("distL", "0"),
                unprefixed_attr("distR", "0"),
            ],
            vec![
                OoxmlNode::Element(extent),
                OoxmlNode::Element(doc_pr),
                OoxmlNode::Element(graphic_with_media),
            ],
        ),
    };
    let drawing_id = alloc.alloc();
    let with_dml = ensure_drawing_ns_bindings(
        part,
        builder.elem(
            drawing_id,
            NodeKind::Drawing,
            "drawing",
            Vec::new(),
            vec![OoxmlNode::Element(container)],
        ),
        &rels_builder,
    );
    let drawing = ensure_ns_bindings_if_absent(
        part,
        with_dml,
        &[("rocx", XmlNamespace::from_uri(ROCX_EXT_NS))],
    );
    (drawing_id, drawing)
}

pub(super) fn prepare_local_media_parts(
    pkg: &mut OoxmlPackage,
    target_part: &PartId,
    spec: &EmbeddedMediaSpec,
) -> Result<PreparedMediaPayload, StoreRejection> {
    let EmbeddedMediaSpec::LocalMedia {
        filename,
        bytes,
        label,
        width_emu,
        height_emu,
        poster_image,
        anchor,
    } = spec
    else {
        return Err(StoreRejection::InvalidOperation(
            "expected LocalMedia spec".to_owned(),
        ));
    };

    let (clean_name, ext, mime, is_video) = validate_media_filename_and_bytes(filename, bytes)?;
    check_raw_memory_budget(pkg, bytes.len())?;
    let clean_label =
        validate_optional_label(label.as_deref())?.unwrap_or_else(|| clean_name.clone());

    let (def_w, def_h) = if is_video {
        (
            DEFAULT_VIDEO_POSTER_WIDTH_EMU,
            DEFAULT_VIDEO_POSTER_HEIGHT_EMU,
        )
    } else {
        (
            DEFAULT_AUDIO_POSTER_WIDTH_EMU,
            DEFAULT_AUDIO_POSTER_HEIGHT_EMU,
        )
    };
    let w_emu = width_emu.unwrap_or(def_w);
    let h_emu = height_emu.unwrap_or(def_h);
    validate_emu_dimensions(w_emu, h_emu)?;

    let kind = if is_video {
        EmbeddedObjectKind::Video
    } else {
        EmbeddedObjectKind::Audio
    };

    let (poster_mime, poster_ext, poster_bytes) = match poster_image {
        Some(poster) => {
            let (pmime, pext) = validate_image_payload(pkg, &poster.content_type, &poster.bytes)?;
            (pmime, pext, poster.bytes.clone())
        }
        None => {
            let w_pt = (w_emu / 12_700).max(60);
            let h_pt = (h_emu / 12_700).max(36);
            (
                "image/svg+xml",
                "svg",
                poster_backdrop_svg(kind, w_pt, h_pt),
            )
        }
    };

    let media_id = allocate_numbered_part_id(pkg, "word/media/media", ext)?;
    let media_target = relative_media_target(target_part, &media_id);
    ensure_raw_part(pkg, media_id.clone(), mime, bytes.clone()).map_err(map_store_err)?;
    let media_rel_type = if is_video {
        REL_TYPE_VIDEO
    } else {
        REL_TYPE_AUDIO
    };
    let media_rid = add_relationship(
        pkg,
        Some(target_part),
        media_rel_type,
        &media_target,
        TargetMode::Internal,
    )
    .map_err(map_store_err)?;

    let poster_id = allocate_media_part_id(pkg, poster_ext)?;
    let poster_target = relative_media_target(target_part, &poster_id);
    ensure_raw_part(pkg, poster_id.clone(), poster_mime, poster_bytes).map_err(map_store_err)?;
    let poster_rid = add_relationship(
        pkg,
        Some(target_part),
        REL_TYPE_IMAGE,
        &poster_target,
        TargetMode::Internal,
    )
    .map_err(map_store_err)?;

    Ok(PreparedMediaPayload {
        kind,
        width_emu: w_emu,
        height_emu: h_emu,
        label: clean_label,
        kind_badge: ext.to_ascii_uppercase(),
        filename: Some(clean_name),
        size_bytes: bytes.len(),
        media_part: Some(media_id),
        media_rid: Some(media_rid),
        poster_part: poster_id,
        poster_rid,
        link_rid: None,
        online_url: None,
        anchor: anchor.clone(),
    })
}

pub(super) fn prepare_online_media_parts(
    pkg: &mut OoxmlPackage,
    target_part: &PartId,
    spec: &EmbeddedMediaSpec,
) -> Result<PreparedMediaPayload, StoreRejection> {
    let EmbeddedMediaSpec::OnlineMedia {
        url,
        title,
        width_emu,
        height_emu,
        anchor,
    } = spec
    else {
        return Err(StoreRejection::InvalidOperation(
            "expected OnlineMedia spec".to_owned(),
        ));
    };

    let clean_url = sanitize_online_media_url(url)?;
    let clean_title =
        validate_optional_label(title.as_deref())?.unwrap_or_else(|| url_host_label(&clean_url));
    let w_emu = width_emu.unwrap_or(DEFAULT_ONLINE_MEDIA_WIDTH_EMU);
    let h_emu = height_emu.unwrap_or(DEFAULT_ONLINE_MEDIA_HEIGHT_EMU);
    validate_emu_dimensions(w_emu, h_emu)?;

    let w_pt = (w_emu / 12_700).max(80);
    let h_pt = (h_emu / 12_700).max(44);
    let poster_bytes = poster_backdrop_svg(EmbeddedObjectKind::OnlineMedia, w_pt, h_pt);

    let poster_id = allocate_media_part_id(pkg, "svg")?;
    let poster_target = relative_media_target(target_part, &poster_id);
    ensure_raw_part(pkg, poster_id.clone(), "image/svg+xml", poster_bytes)
        .map_err(map_store_err)?;
    let poster_rid = add_relationship(
        pkg,
        Some(target_part),
        REL_TYPE_IMAGE,
        &poster_target,
        TargetMode::Internal,
    )
    .map_err(map_store_err)?;
    let link_rid = add_relationship(
        pkg,
        Some(target_part),
        REL_TYPE_HYPERLINK,
        &clean_url,
        TargetMode::External,
    )
    .map_err(map_store_err)?;

    Ok(PreparedMediaPayload {
        kind: EmbeddedObjectKind::OnlineMedia,
        width_emu: w_emu,
        height_emu: h_emu,
        label: clean_title,
        kind_badge: "WEB".to_owned(),
        filename: None,
        size_bytes: 0,
        media_part: None,
        media_rid: None,
        poster_part: poster_id,
        poster_rid,
        link_rid: Some(link_rid),
        online_url: Some(clean_url),
        anchor: anchor.clone(),
    })
}

pub(crate) fn apply_insert_embedded_media(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    paragraph_id: NodeId,
    offset: usize,
    spec: &EmbeddedMediaSpec,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let anchor_opt = match spec {
        EmbeddedMediaSpec::LocalMedia { anchor, .. }
        | EmbeddedMediaSpec::OnlineMedia { anchor, .. } => anchor.as_ref(),
    };
    if let Some(anc) = anchor_opt {
        validate_position_spec(anc.position)?;
        validate_wrap_spec(&anc.wrap, false)?;
    }

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para =
        require_paragraph_editable(&part, index, paragraph_id, offset, offset, true)?.clone();

    let prepared = match spec {
        EmbeddedMediaSpec::LocalMedia { .. } => prepare_local_media_parts(pkg, target_part, spec)?,
        EmbeddedMediaSpec::OnlineMedia { .. } => {
            prepare_online_media_parts(pkg, target_part, spec)?
        }
    };

    let meta = MediaExtMeta {
        kind: prepared.kind,
        filename: prepared.filename.as_deref(),
        kind_badge: &prepared.kind_badge,
        size_bytes: prepared.size_bytes,
        label: &prepared.label,
        media_rel_id: prepared.media_rid.as_deref(),
        online_url: prepared.online_url.as_deref(),
    };
    let (drawing_id, drawing) = build_media_drawing_node(
        &part,
        &prepared.poster_rid,
        prepared.link_rid.as_deref(),
        &meta,
        (prepared.width_emu, prepared.height_emu),
        prepared.anchor.as_ref(),
        alloc,
    );

    let builder = WmlBuilder::for_part(&part);
    let run = builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(drawing)],
    );
    let updated_para = insert_inline_nodes_at_offset(
        &para,
        offset,
        vec![OoxmlNode::Element(run)],
        InlineInsertOptions {
            allow_inside_hyperlink: true,
            allow_inside_sdt: true,
        },
        &builder,
        alloc,
    )?;
    let updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    let mut touched_parts = vec![target_part.clone(), prepared.poster_part];
    if let Some(mp) = prepared.media_part {
        push_unique_part(&mut touched_parts, mp);
    }
    if let Ok(rels_part) = rels_part_for(Some(target_part)) {
        push_unique_part(&mut touched_parts, rels_part);
    }

    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: vec![paragraph_id],
        created_nodes: vec![drawing_id],
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

pub(crate) fn apply_delete_embedded_object(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    node_id: NodeId,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let elem = find_element_indexed(&part, index, node_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();

    let is_supported = elem.kind == NodeKind::EmbeddedObject
        || (elem.kind == NodeKind::Drawing && drawing_has_media_marker(&elem));
    if !is_supported {
        return Err(StoreRejection::InvalidOperation(
            "target node must be an embedded <w:object> or media <w:drawing>".to_owned(),
        ));
    }
    if has_revision_ancestor(&part, index, node_id) || subtree_has_revision_markup(&elem) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let lock = ancestor_sdt_lock(&part, index, node_id);
    if lock.content_locked || lock.data_bound {
        return Err(StoreRejection::ContentControlLocked);
    }

    let mut rids = Vec::new();
    collect_drawing_rel_ids(&elem, &mut rids);

    let loc = index
        .location(node_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let run_id = loc.parent.ok_or(StoreRejection::NodeNotFound)?;
    let run = find_element_indexed(&part, index, run_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();

    let mut next_run_children = run.children.to_vec();
    next_run_children.remove(loc.child_index);

    let run_now_empty = is_run_like(&run)
        && !next_run_children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| !is_rpr(e));

    let mut deleted = Vec::new();
    let (updated_part, dirty_node) = if run_now_empty
        && let Some(run_loc) = index.location(run_id)
        && let Some(parent_id) = run_loc.parent
    {
        collect_subtree_ids(&run, &mut deleted);
        let parent = find_element_indexed(&part, index, parent_id)
            .ok_or(StoreRejection::NodeNotFound)?
            .clone();
        let mut p_ch = parent.children.to_vec();
        p_ch.remove(run_loc.child_index);
        (
            replace_element_in_part(&part, index, parent_id, parent.with_children(p_ch))?,
            parent_id,
        )
    } else {
        collect_subtree_ids(&elem, &mut deleted);
        (
            replace_element_in_part(&part, index, run_id, run.with_children(next_run_children))?,
            run_id,
        )
    };

    let mut touched_parts = vec![target_part.clone()];
    for rid in &rids {
        gc_removed_drawing_rel(pkg, &updated_part, target_part, rid, &mut touched_parts)?;
    }

    commit_part_to_package(pkg, index, updated_part);
    let impact = if touched_parts.len() > 1 {
        ImpactClass::Global
    } else {
        ImpactClass::TextLocal
    };
    Ok(AppliedOpSummary {
        impact,
        dirty_nodes: vec![dirty_node],
        created_nodes: Vec::new(),
        deleted_nodes: deleted,
        touched_parts,
    })
}

pub(super) fn upsert_attr(
    attrs: &[OoxmlAttribute],
    replacement: OoxmlAttribute,
) -> Vec<OoxmlAttribute> {
    let mut out = Vec::with_capacity(attrs.len() + 1);
    let mut replaced = false;
    for attr in attrs {
        if attr.namespace == replacement.namespace && attr.local_name == replacement.local_name {
            if !replaced {
                out.push(replacement.clone());
                replaced = true;
            }
        } else {
            out.push(attr.clone());
        }
    }
    if !replaced {
        out.push(replacement);
    }
    out
}

pub(super) fn rewrite_descendants(
    elem: &Arc<OoxmlElement>,
    transform: &mut dyn FnMut(&Arc<OoxmlElement>) -> Option<Arc<OoxmlElement>>,
) -> Arc<OoxmlElement> {
    let mut next_children = Vec::with_capacity(elem.children.len());
    let mut any_changed = false;
    for ch in &elem.children {
        if let OoxmlNode::Element(ce) = ch {
            let rewritten = rewrite_descendants(ce, transform);
            if !Arc::ptr_eq(&rewritten, ce) {
                any_changed = true;
            }
            next_children.push(OoxmlNode::Element(rewritten));
        } else {
            next_children.push(ch.clone());
        }
    }
    let cur = if any_changed {
        elem.with_children(next_children)
    } else {
        Arc::clone(elem)
    };
    transform(&cur).unwrap_or(cur)
}

pub(super) fn apply_update_ole_object(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target: &UpdateTarget<'_>,
    display_as_icon: bool,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let draw_aspect = if display_as_icon { "Icon" } else { "Content" };
    let icon_flag = if display_as_icon { "1" } else { "0" };
    let has_rocx_att = find_descendant(target.elem, &|e| {
        e.local_name.as_ref() == "attachment" && e.namespace.as_str() == ROCX_EXT_NS
    })
    .is_some();

    let mut updated_elem = rewrite_descendants(target.elem, &mut |el| {
        if el.namespace.as_str() == OLE_OFFICE_NS && el.local_name.as_ref() == "OLEObject" {
            let attrs = upsert_attr(&el.attributes, unprefixed_attr("DrawAspect", draw_aspect));
            return Some(el.with_attributes(attrs));
        }
        if el.namespace.as_str() == ROCX_EXT_NS && el.local_name.as_ref() == "attachment" {
            let attrs = upsert_attr(&el.attributes, unprefixed_attr("displayAsIcon", icon_flag));
            return Some(el.with_attributes(attrs));
        }
        None
    });

    if !has_rocx_att {
        let mut children = updated_elem.children.to_vec();
        children.push(OoxmlNode::Element(rocx_ext_elem(
            alloc,
            "attachment",
            vec![unprefixed_attr("displayAsIcon", icon_flag)],
            Vec::new(),
        )));
        updated_elem = ensure_ns_bindings_if_absent(
            target.part,
            updated_elem.with_children(children),
            &[("rocx", XmlNamespace::from_uri(ROCX_EXT_NS))],
        );
    }

    let node_id = target.elem.id;
    let updated_part = replace_element_in_part(target.part, index, node_id, updated_elem)?;
    commit_part_to_package(pkg, index, updated_part);
    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes: vec![node_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target.target_part.clone()],
    })
}

pub(super) fn apply_update_local_media_card(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target: &UpdateTarget<'_>,
    summary: &EmbeddedObjectSummary,
    label: Option<&str>,
    poster_image: Option<&MediaPosterImage>,
) -> Result<AppliedOpSummary, StoreRejection> {
    let clean_label = validate_optional_label(label)?;
    let eff_label = clean_label
        .or_else(|| summary.filename.clone())
        .unwrap_or_else(|| summary.label.clone());

    let mut touched_parts = vec![target.target_part.clone()];
    let mut new_poster_rid: Option<String> = None;
    let mut old_poster_rid: Option<String> = None;

    if let Some(poster) = poster_image {
        check_raw_memory_budget(pkg, poster.bytes.len())?;
        let (pmime, pext) = validate_image_payload(pkg, &poster.content_type, &poster.bytes)?;
        let poster_id = allocate_media_part_id(pkg, pext)?;
        let poster_target = relative_media_target(target.target_part, &poster_id);
        ensure_raw_part(pkg, poster_id.clone(), pmime, poster.bytes.clone())
            .map_err(map_store_err)?;
        let pr = add_relationship(
            pkg,
            Some(target.target_part),
            REL_TYPE_IMAGE,
            &poster_target,
            TargetMode::Internal,
        )
        .map_err(map_store_err)?;
        new_poster_rid = Some(pr);
        old_poster_rid = find_descendant(target.elem, &|e| e.kind == NodeKind::PictureBlip)
            .and_then(|b| b.attr(&XmlNamespace::Rels, "embed"))
            .map(str::to_owned);
        push_unique_part(&mut touched_parts, poster_id);
        if let Ok(rels_part) = rels_part_for(Some(target.target_part)) {
            push_unique_part(&mut touched_parts, rels_part);
        }
    }

    let rels_builder = RelsAttrBuilder::for_part(target.part);
    let updated_elem = rewrite_descendants(target.elem, &mut |el| {
        if el.kind == NodeKind::DrawingDocPr {
            let attrs = upsert_attr(&el.attributes, unprefixed_attr("name", eff_label.as_str()));
            let attrs = upsert_attr(&attrs, unprefixed_attr("descr", eff_label.as_str()));
            return Some(el.with_attributes(attrs));
        }
        if el.namespace.as_str() == ROCX_EXT_NS && el.local_name.as_ref() == "media" {
            let attrs = upsert_attr(&el.attributes, unprefixed_attr("label", eff_label.as_str()));
            return Some(el.with_attributes(attrs));
        }
        if el.kind == NodeKind::PictureBlip
            && let Some(ref prid) = new_poster_rid
        {
            let attrs = upsert_attr(&el.attributes, rels_builder.attr("embed", prid));
            return Some(el.with_attributes(attrs));
        }
        None
    });

    let node_id = target.elem.id;
    let updated_part = replace_element_in_part(target.part, index, node_id, updated_elem)?;
    if let Some(old_rid) = old_poster_rid
        && Some(old_rid.as_str()) != new_poster_rid.as_deref()
    {
        gc_removed_drawing_rel(
            pkg,
            &updated_part,
            target.target_part,
            &old_rid,
            &mut touched_parts,
        )?;
    }
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: vec![node_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

pub(super) fn apply_update_online_media_card(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target: &UpdateTarget<'_>,
    url: &str,
    title: Option<&str>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let clean_url = sanitize_online_media_url(url)?;
    let clean_title = validate_optional_label(title)?;
    let eff_label = clean_title.unwrap_or_else(|| url_host_label(&clean_url));

    let rels_builder = RelsAttrBuilder::for_part(target.part);
    let new_link_rid = add_relationship(
        pkg,
        Some(target.target_part),
        REL_TYPE_HYPERLINK,
        &clean_url,
        TargetMode::External,
    )
    .map_err(map_store_err)?;
    let old_link_rid = find_descendant(target.elem, &|e| {
        e.namespace == XmlNamespace::DrawingMl && e.local_name.as_ref() == "hlinkClick"
    })
    .and_then(|h| h.attr(&XmlNamespace::Rels, "id"))
    .map(str::to_owned);

    let has_hlink = old_link_rid.is_some();
    let updated_elem = rewrite_descendants(target.elem, &mut |el| {
        if el.kind == NodeKind::DrawingDocPr {
            let attrs = upsert_attr(&el.attributes, unprefixed_attr("name", eff_label.as_str()));
            let attrs = upsert_attr(&attrs, unprefixed_attr("descr", eff_label.as_str()));
            let with_attrs = el.with_attributes(attrs);
            if has_hlink {
                return Some(with_attrs);
            }
            return Some(attach_hlink_click_to_doc_pr(
                with_attrs,
                &new_link_rid,
                &rels_builder,
                alloc,
            ));
        }
        if el.namespace == XmlNamespace::DrawingMl && el.local_name.as_ref() == "hlinkClick" {
            let attrs = upsert_attr(&el.attributes, rels_builder.attr("id", &new_link_rid));
            return Some(el.with_attributes(attrs));
        }
        if el.namespace.as_str() == ROCX_EXT_NS && el.local_name.as_ref() == "media" {
            let attrs = upsert_attr(&el.attributes, unprefixed_attr("url", clean_url.as_str()));
            let attrs = upsert_attr(&attrs, unprefixed_attr("label", eff_label.as_str()));
            return Some(el.with_attributes(attrs));
        }
        None
    });

    let node_id = target.elem.id;
    let updated_part = replace_element_in_part(target.part, index, node_id, updated_elem)?;
    let mut touched_parts = vec![target.target_part.clone()];
    if let Ok(rels_part) = rels_part_for(Some(target.target_part)) {
        push_unique_part(&mut touched_parts, rels_part);
    }
    if let Some(old_rid) = old_link_rid
        && old_rid != new_link_rid
    {
        let mut remaining_rids = Vec::new();
        collect_drawing_rel_ids(&updated_part.root, &mut remaining_rids);
        if !remaining_rids.iter().any(|r| r == &old_rid) {
            let _ =
                crate::package_edit::remove_relationship(pkg, Some(target.target_part), &old_rid)
                    .map_err(map_store_err)?;
        }
    }
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: vec![node_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}
