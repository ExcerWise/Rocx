use super::{
    AppliedOpSummary, BTreeSet, EmbeddedObjectKind, EmbeddedObjectSummary,
    EmbeddedObjectUpdateSpec, NodeId, NodeIdAllocator, NodeKind, OLE_OFFICE_NS, OoxmlElement,
    OoxmlPackage, PartId, PartIndex, ROCX_EXT_NS, StoreRejection, TargetMode, UpdateTarget,
    XmlNamespace, ancestor_sdt_lock, apply_update_local_media_card, apply_update_ole_object,
    apply_update_online_media_card, check_payload_bounds_and_magic, escape_xml,
    find_element_in_part, find_element_indexed, format_byte_size_label, has_revision_ancestor,
    sanitize_online_media_url, subtree_has_revision_markup, url_host_label,
};

pub(crate) fn apply_update_embedded_object(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    node_id: NodeId,
    spec: &EmbeddedObjectUpdateSpec,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let elem = find_element_indexed(&part, index, node_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();

    if has_revision_ancestor(&part, index, node_id) || subtree_has_revision_markup(&elem) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let lock = ancestor_sdt_lock(&part, index, node_id);
    if lock.content_locked || lock.data_bound {
        return Err(StoreRejection::ContentControlLocked);
    }
    let summary = read_embedded_object_summary(pkg, target_part, &elem, None).ok_or_else(|| {
        StoreRejection::InvalidOperation(
            "target node must be an embedded <w:object> or media <w:drawing>".to_owned(),
        )
    })?;
    let target = UpdateTarget {
        target_part,
        part: &part,
        elem: &elem,
    };

    match spec {
        EmbeddedObjectUpdateSpec::Ole { display_as_icon } => {
            if summary.kind != EmbeddedObjectKind::OleObject {
                return Err(StoreRejection::InvalidOperation(
                    "displayAsIcon update requires an embedded <w:object>".to_owned(),
                ));
            }
            apply_update_ole_object(pkg, index, &target, *display_as_icon, alloc)
        }
        EmbeddedObjectUpdateSpec::Media {
            label,
            poster_image,
        } => {
            if !matches!(
                summary.kind,
                EmbeddedObjectKind::Audio | EmbeddedObjectKind::Video
            ) {
                return Err(StoreRejection::InvalidOperation(
                    "media update requires an embedded audio or video card".to_owned(),
                ));
            }
            apply_update_local_media_card(
                pkg,
                index,
                &target,
                &summary,
                label.as_deref(),
                poster_image.as_ref(),
            )
        }
        EmbeddedObjectUpdateSpec::OnlineMedia { url, title } => {
            if summary.kind != EmbeddedObjectKind::OnlineMedia {
                return Err(StoreRejection::InvalidOperation(
                    "online media update requires an OnlineMedia card".to_owned(),
                ));
            }
            apply_update_online_media_card(pkg, index, &target, url, title.as_deref(), alloc)
        }
    }
}

pub(super) fn find_descendant<'a>(
    root: &'a OoxmlElement,
    pred: &impl Fn(&OoxmlElement) -> bool,
) -> Option<&'a OoxmlElement> {
    let mut stack = vec![root];
    while let Some(el) = stack.pop() {
        if pred(el) {
            return Some(el);
        }
        for c in el.children.iter().rev() {
            if let Some(ce) = c.as_element() {
                stack.push(ce);
            }
        }
    }
    None
}

pub(super) fn drawing_has_media_marker(drawing: &OoxmlElement) -> bool {
    find_descendant(drawing, &|el| {
        (el.namespace == XmlNamespace::DrawingMl
            && matches!(el.local_name.as_ref(), "videoFile" | "audioFile"))
            || (el.namespace.as_str() == ROCX_EXT_NS && el.local_name.as_ref() == "media")
    })
    .is_some()
}

pub(super) fn ext_from_name(name: &str) -> Option<String> {
    let leaf = name.rsplit('/').next().unwrap_or(name);
    let (_, ext) = leaf.rsplit_once('.')?;
    (!ext.is_empty()).then(|| ext.to_ascii_lowercase())
}

pub(super) fn read_ole_summary(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    elem: &OoxmlElement,
    paragraph_id: Option<NodeId>,
) -> Option<EmbeddedObjectSummary> {
    let ole_obj = find_descendant(elem, &|e| {
        e.local_name.as_ref() == "OLEObject" && e.namespace.as_str() == OLE_OFFICE_NS
    });
    let rocx_att = find_descendant(elem, &|e| {
        e.local_name.as_ref() == "attachment" && e.namespace.as_str() == ROCX_EXT_NS
    });
    if ole_obj.is_none() && rocx_att.is_none() {
        return None;
    }

    let rel_id = ole_obj.and_then(|o| o.attr(&XmlNamespace::Rels, "id"));
    let target_part = rel_id.and_then(|rid| {
        pkg.relationships()
            .find_by_id(Some(part_id), rid)
            .filter(|r| r.target_mode == TargetMode::Internal)
            .and_then(|r| r.resolved_target.clone())
    });

    let prog_id = ole_obj
        .and_then(|o| o.attr(&XmlNamespace::None, "ProgID"))
        .map(str::to_owned);
    let display_as_icon = ole_obj
        .and_then(|o| o.attr(&XmlNamespace::None, "DrawAspect"))
        .is_some_and(|v| v.eq_ignore_ascii_case("Icon"))
        || rocx_att
            .and_then(|a| a.attr(&XmlNamespace::None, "displayAsIcon"))
            .is_some_and(|v| v == "1");

    let filename = rocx_att
        .and_then(|a| a.attr(&XmlNamespace::None, "filename"))
        .map(str::to_owned)
        .or_else(|| {
            target_part
                .as_ref()
                .and_then(|p| p.as_str().rsplit('/').next().map(str::to_owned))
        });

    let size_bytes = target_part
        .as_ref()
        .and_then(|p| pkg.raw_part(p))
        .map(<[u8]>::len)
        .or_else(|| {
            rocx_att
                .and_then(|a| a.attr(&XmlNamespace::None, "sizeBytes"))
                .and_then(|s| s.parse::<usize>().ok())
        })
        .unwrap_or(0);

    let kind_badge = rocx_att
        .and_then(|a| a.attr(&XmlNamespace::None, "kindBadge"))
        .map(str::to_owned)
        .or_else(|| {
            filename
                .as_deref()
                .and_then(ext_from_name)
                .map(|e| e.to_ascii_uppercase())
        })
        .unwrap_or_else(|| "OLE".to_owned());

    let label = filename
        .clone()
        .or_else(|| prog_id.clone())
        .unwrap_or_else(|| "Embedded Object".to_owned());

    Some(EmbeddedObjectSummary {
        node_id: elem.id,
        part_id: part_id.clone(),
        paragraph_id,
        kind: EmbeddedObjectKind::OleObject,
        label,
        filename,
        kind_badge,
        size_label: format_byte_size_label(size_bytes),
        size_bytes,
        prog_id,
        online_url: None,
        target_part,
        display_as_icon,
    })
}

pub(super) fn read_media_drawing_summary(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    elem: &OoxmlElement,
    paragraph_id: Option<NodeId>,
) -> Option<EmbeddedObjectSummary> {
    let rocx_media = find_descendant(elem, &|e| {
        e.local_name.as_ref() == "media" && e.namespace.as_str() == ROCX_EXT_NS
    });
    let video_el = find_descendant(elem, &|e| {
        e.namespace == XmlNamespace::DrawingMl && e.local_name.as_ref() == "videoFile"
    });
    let audio_el = find_descendant(elem, &|e| {
        e.namespace == XmlNamespace::DrawingMl && e.local_name.as_ref() == "audioFile"
    });

    if rocx_media.is_none() && video_el.is_none() && audio_el.is_none() {
        return None;
    }

    let kind = match rocx_media.and_then(|m| m.attr(&XmlNamespace::None, "kind")) {
        Some("audio") => EmbeddedObjectKind::Audio,
        Some("video") => EmbeddedObjectKind::Video,
        Some("online") => EmbeddedObjectKind::OnlineMedia,
        _ if audio_el.is_some() => EmbeddedObjectKind::Audio,
        _ => EmbeddedObjectKind::Video,
    };

    let media_rid = video_el
        .or(audio_el)
        .and_then(|el| el.attr(&XmlNamespace::Rels, "link"));
    let media_rel = media_rid.and_then(|rid| pkg.relationships().find_by_id(Some(part_id), rid));
    let target_part = media_rel
        .filter(|r| r.target_mode == TargetMode::Internal)
        .and_then(|r| r.resolved_target.clone());

    let online_url = rocx_media
        .and_then(|m| m.attr(&XmlNamespace::None, "url"))
        .and_then(|u| sanitize_online_media_url(u).ok())
        .or_else(|| {
            media_rel
                .filter(|r| r.target_mode == TargetMode::External)
                .and_then(|r| sanitize_online_media_url(&r.raw_target).ok())
        });

    let filename = rocx_media
        .and_then(|m| m.attr(&XmlNamespace::None, "filename"))
        .map(str::to_owned)
        .or_else(|| {
            target_part
                .as_ref()
                .and_then(|p| p.as_str().rsplit('/').next().map(str::to_owned))
        });

    let size_bytes = target_part
        .as_ref()
        .and_then(|p| pkg.raw_part(p))
        .map(<[u8]>::len)
        .or_else(|| {
            rocx_media
                .and_then(|m| m.attr(&XmlNamespace::None, "sizeBytes"))
                .and_then(|s| s.parse::<usize>().ok())
        })
        .unwrap_or(0);

    let doc_pr_name = find_descendant(elem, &|e| e.kind == NodeKind::DrawingDocPr)
        .and_then(|dp| dp.attr(&XmlNamespace::None, "name"))
        .map(str::to_owned);

    let label = rocx_media
        .and_then(|m| m.attr(&XmlNamespace::None, "label"))
        .map(str::to_owned)
        .or_else(|| filename.clone())
        .or(doc_pr_name)
        .or_else(|| online_url.as_deref().map(url_host_label))
        .unwrap_or_else(|| "Embedded Media".to_owned());

    let kind_badge = rocx_media
        .and_then(|m| m.attr(&XmlNamespace::None, "kindBadge"))
        .map(str::to_owned)
        .or_else(|| {
            filename
                .as_deref()
                .and_then(ext_from_name)
                .map(|e| e.to_ascii_uppercase())
        })
        .unwrap_or_else(|| match kind {
            EmbeddedObjectKind::Audio => "AUDIO".to_owned(),
            EmbeddedObjectKind::Video => "VIDEO".to_owned(),
            EmbeddedObjectKind::OnlineMedia => "WEB".to_owned(),
            EmbeddedObjectKind::OleObject => "OLE".to_owned(),
        });

    let size_label = if kind == EmbeddedObjectKind::OnlineMedia {
        online_url
            .as_deref()
            .map_or_else(|| "Online".to_owned(), url_host_label)
    } else {
        format_byte_size_label(size_bytes)
    };

    Some(EmbeddedObjectSummary {
        node_id: elem.id,
        part_id: part_id.clone(),
        paragraph_id,
        kind,
        label,
        filename,
        kind_badge,
        size_label,
        size_bytes,
        prog_id: None,
        online_url,
        target_part,
        display_as_icon: false,
    })
}

/// Reads an [`EmbeddedObjectSummary`] for `elem` (`<w:object>` or media `<w:drawing>`), if applicable.
#[must_use]
pub fn read_embedded_object_summary(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    elem: &OoxmlElement,
    paragraph_id: Option<NodeId>,
) -> Option<EmbeddedObjectSummary> {
    match elem.kind {
        NodeKind::EmbeddedObject => read_ole_summary(pkg, part_id, elem, paragraph_id),
        NodeKind::Drawing => read_media_drawing_summary(pkg, part_id, elem, paragraph_id),
        _ => None,
    }
}

pub(super) fn collect_summaries_in_elem(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    elem: &OoxmlElement,
    cur_para_id: Option<NodeId>,
    out: &mut Vec<EmbeddedObjectSummary>,
    visited: &mut BTreeSet<NodeId>,
) {
    let next_para = if elem.kind == NodeKind::Paragraph {
        Some(elem.id)
    } else {
        cur_para_id
    };
    if matches!(elem.kind, NodeKind::EmbeddedObject | NodeKind::Drawing)
        && visited.insert(elem.id)
        && let Some(summary) = read_embedded_object_summary(pkg, part_id, elem, next_para)
    {
        out.push(summary);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_summaries_in_elem(pkg, part_id, ce, next_para, out, visited);
        }
    }
}

/// Lists all embedded OLE attachments and media/online-media cards across `pkg` in deterministic order.
#[must_use]
pub fn list_embedded_objects(pkg: &OoxmlPackage) -> Vec<EmbeddedObjectSummary> {
    let mut out = Vec::new();
    for (part_id, part) in pkg.parts() {
        if part_id.as_str().ends_with(".rels") {
            continue;
        }
        let mut visited = BTreeSet::new();
        collect_summaries_in_elem(pkg, part_id, &part.root, None, &mut out, &mut visited);
    }
    out
}

/// Extracts raw bytes and sanitized filename for `node_id` inside `part_id` from `pkg`.
pub fn extract_embedded_object_bytes_in_part(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    node_id: NodeId,
) -> Result<(String, Vec<u8>), StoreRejection> {
    let part = pkg.part(part_id).ok_or(StoreRejection::NodeNotFound)?;
    let elem = find_element_in_part(part, node_id).ok_or(StoreRejection::NodeNotFound)?;
    let summary = read_embedded_object_summary(pkg, part_id, elem, None).ok_or_else(|| {
        StoreRejection::InvalidOperation(
            "target node is not an embedded OLE object or media card".to_owned(),
        )
    })?;
    if summary.kind == EmbeddedObjectKind::OnlineMedia {
        return Err(StoreRejection::InvalidOperation(
            "online media link cards have no embedded binary payload to extract".to_owned(),
        ));
    }
    let target = summary.target_part.ok_or_else(|| {
        StoreRejection::InvalidOperation(
            "embedded object has no internal OPC payload part".to_owned(),
        )
    })?;
    let bytes = pkg
        .raw_part(&target)
        .ok_or(StoreRejection::NodeNotFound)?
        .to_vec();
    check_payload_bounds_and_magic(&bytes)?;
    let out_name = summary
        .filename
        .unwrap_or_else(|| format!("extracted_{}", node_id.0));
    Ok((out_name, bytes))
}

/// Extracts raw bytes and sanitized filename for `node_id` across `pkg` (checking main part first).
pub fn extract_embedded_object_bytes(
    pkg: &OoxmlPackage,
    node_id: NodeId,
) -> Result<(String, Vec<u8>), StoreRejection> {
    let main_id = pkg.main_part_id();
    if let Some(part) = pkg.part(main_id)
        && find_element_in_part(part, node_id).is_some()
    {
        return extract_embedded_object_bytes_in_part(pkg, main_id, node_id);
    }
    for (part_id, part) in pkg.parts() {
        if part_id == main_id || part_id.as_str().ends_with(".rels") {
            continue;
        }
        if find_element_in_part(part, node_id).is_some() {
            return extract_embedded_object_bytes_in_part(pkg, part_id, node_id);
        }
    }
    Err(StoreRejection::NodeNotFound)
}

/// Helper used by SVG poster generation or UI previews; escapes label safely.
#[must_use]
pub fn safe_svg_label(label: &str) -> String {
    escape_xml(label).map_or_else(|_| String::new(), std::borrow::Cow::into_owned)
}
