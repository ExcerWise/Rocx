use super::{
    AppliedOpSummary, Arc, ContentControlValue, DEFAULT_PICTURE_EMU, ImpactClass, MAX_PICTURE_EMU,
    MIN_PICTURE_EMU, NodeId, NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode,
    OoxmlPackage, OoxmlSignatureProvider, PartId, PartIndex, PicturePartsArgs, PictureSdtValueArgs,
    REL_TYPE_IMAGE, RelsAttrBuilder, SdtContentUpdate, SdtTypeTag, StoreRejection, TargetMode,
    WmlBuilder, XmlNamespace, add_relationship, allocate_media_part_id, allocate_unique_doc_pr_id,
    ancestor_data_bound_sdt_resolvable, ancestor_sdt_lock, bound_xml_string_for_value,
    build_doc_pr, build_graphic_subtree, build_updated_sdt_content, check_signature_sdt_target,
    classify_sdt_type, clone_subtree_fresh_ids, collect_drawing_rel_ids, collect_subtree_ids,
    commit_part_to_package, ensure_drawing_ns_bindings, ensure_ns_bindings_if_absent,
    ensure_raw_part, find_element_indexed, find_ppr, find_sdt_pr, gc_removed_drawing_rel,
    has_revision_ancestor, insert_sdt_pr_child_in_schema_order, is_block_level_sdt,
    is_valid_xml_text, map_store_err, parse_data_binding, push_unique_part, relative_media_target,
    rels_part_for, remove_unprefixed_attr, replace_element_in_part, resolve_sdt_binding_target,
    sdt_content_index, sdt_own_lock_state, subtree_has_locked_sdt, subtree_has_revision_markup,
    unprefixed_attr, upsert_unprefixed_attr, validate_image_payload, validate_inline_plain_text,
    validate_non_empty_xml, w14_attr, w14_elem, wp_elem, write_back_and_refresh_siblings,
};

pub(super) fn checkbox_glyph_for(checkbox_elem: &OoxmlElement, checked: bool) -> String {
    let target_kind = if checked {
        NodeKind::ContentControlCheckedState
    } else {
        NodeKind::ContentControlUncheckedState
    };
    if let Some(hex_val) = checkbox_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == target_kind)
        .and_then(|e| {
            e.attr(&XmlNamespace::W14, "val")
                .or_else(|| e.attr(&XmlNamespace::None, "val"))
        })
        && let Ok(code) = u32::from_str_radix(hex_val.trim(), 16)
        && let Some(ch) = char::from_u32(code)
    {
        return ch.to_string();
    }
    if checked {
        "\u{2612}".to_owned()
    } else {
        "\u{2610}".to_owned()
    }
}

pub(super) fn update_checkbox_pr(
    pr: &OoxmlElement,
    checked: bool,
    alloc: &mut NodeIdAllocator,
) -> (Arc<OoxmlElement>, String) {
    let mut glyph = if checked {
        "\u{2612}".to_owned()
    } else {
        "\u{2610}".to_owned()
    };
    let next_children: Vec<OoxmlNode> = pr
        .children
        .iter()
        .map(|node| {
            let Some(ce) = node.as_element() else {
                return node.clone();
            };
            if ce.kind != NodeKind::ContentControlCheckbox {
                return node.clone();
            }
            glyph = checkbox_glyph_for(ce, checked);
            let mut inner: Vec<OoxmlNode> = Vec::with_capacity(ce.children.len() + 1);
            inner.push(OoxmlNode::Element(w14_elem(
                alloc,
                NodeKind::ContentControlChecked,
                "checked",
                vec![w14_attr("val", if checked { "1" } else { "0" })],
                Vec::new(),
            )));
            for c in &ce.children {
                if c.as_element()
                    .is_none_or(|e| e.kind != NodeKind::ContentControlChecked)
                {
                    inner.push(c.clone());
                }
            }
            OoxmlNode::Element(ce.with_children(inner))
        })
        .collect();
    (pr.with_children(next_children), glyph)
}

pub(super) fn resolve_dropdown_display(
    pr: &OoxmlElement,
    combo_box: bool,
    requested: &str,
) -> Result<String, StoreRejection> {
    validate_inline_plain_text("list value", requested)?;
    let list_elem = pr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| {
            matches!(
                e.kind,
                NodeKind::ContentControlDropDownList | NodeKind::ContentControlComboBox
            )
        });
    if let Some(list) = list_elem {
        for item in &list.children {
            let Some(ie) = item.as_element() else {
                continue;
            };
            if ie.kind != NodeKind::ContentControlListItem {
                continue;
            }
            let val = ie.wml_attr("value");
            let disp = ie.wml_attr("displayText");
            if val == Some(requested) || disp == Some(requested) {
                return Ok(disp.or(val).unwrap_or(requested).to_owned());
            }
        }
    }
    if combo_box {
        Ok(requested.to_owned())
    } else {
        Err(StoreRejection::InvalidArgs(format!(
            "list value `{requested}` does not match any dropDownList entry"
        )))
    }
}

pub(super) fn update_date_pr_full_date(
    pr: &OoxmlElement,
    full_date: Option<&str>,
    builder: &WmlBuilder,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    if let Some(fd) = full_date {
        validate_non_empty_xml("date full_date", fd)?;
        validate_inline_plain_text("date full_date", fd)?;
    }
    let next_children: Vec<OoxmlNode> = pr
        .children
        .iter()
        .map(|node| {
            let Some(ce) = node.as_element() else {
                return node.clone();
            };
            if ce.kind != NodeKind::ContentControlDate {
                return node.clone();
            }
            let mut attrs: Vec<OoxmlAttribute> = ce
                .attributes
                .iter()
                .filter(|a| {
                    !(a.namespace == XmlNamespace::Wml && a.local_name.as_ref() == "fullDate")
                })
                .cloned()
                .collect();
            if let Some(fd) = full_date {
                attrs.push(builder.attr("fullDate", fd));
            }
            OoxmlNode::Element(builder.with_updated_attrs(ce, attrs, None))
        })
        .collect();
    Ok(pr.with_children(next_children))
}

pub(super) fn set_or_clear_showing_plc_hdr(
    pr: &OoxmlElement,
    show: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut children: Vec<OoxmlNode> = pr
        .children
        .iter()
        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("showingPlcHdr")))
        .cloned()
        .collect();
    if show {
        insert_sdt_pr_child_in_schema_order(
            &mut children,
            builder.generic_wml(alloc.alloc(), "showingPlcHdr", Vec::new(), Vec::new()),
        );
    }
    pr.with_children(children)
}

pub(super) fn clear_showing_plc_hdr(pr: &OoxmlElement) -> Arc<OoxmlElement> {
    let kept: Vec<OoxmlNode> = pr
        .children
        .iter()
        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("showingPlcHdr")))
        .cloned()
        .collect();
    pr.with_children(kept)
}

pub(super) fn read_placeholder_text(pr: &OoxmlElement) -> Option<String> {
    let ph = pr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("placeholder"))?;
    ph.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("docPart"))
        .and_then(|d| d.wml_attr("val"))
        .or_else(|| ph.wml_attr("val"))
        .map(str::to_owned)
}

pub(super) fn probe_raster_px(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() >= 24 && &bytes[0..8] == b"\x89PNG\r\n\x1a\n" {
        let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        return (w > 0 && h > 0).then_some((w, h));
    }
    if bytes.len() >= 10 && (&bytes[0..6] == b"GIF87a" || &bytes[0..6] == b"GIF89a") {
        let w = u32::from(u16::from_le_bytes([bytes[6], bytes[7]]));
        let h = u32::from(u16::from_le_bytes([bytes[8], bytes[9]]));
        return (w > 0 && h > 0).then_some((w, h));
    }
    if bytes.len() >= 26 && &bytes[0..2] == b"BM" {
        let w = i32::from_le_bytes([bytes[18], bytes[19], bytes[20], bytes[21]]).unsigned_abs();
        let h = i32::from_le_bytes([bytes[22], bytes[23], bytes[24], bytes[25]]).unsigned_abs();
        return (w > 0 && h > 0).then_some((w, h));
    }
    if bytes.len() >= 4 && bytes[0] == 0xFF && bytes[1] == 0xD8 {
        return probe_jpeg_px(bytes);
    }
    None
}

pub(super) fn probe_jpeg_px(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut pos = 2usize;
    while pos + 3 < bytes.len() {
        while pos < bytes.len() && bytes[pos] == 0xFF {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        let marker = bytes[pos];
        pos += 1;
        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        if matches!(marker, 0x00 | 0x01 | 0xD0..=0xD7) {
            continue;
        }
        if pos + 2 > bytes.len() {
            break;
        }
        let seg_len = usize::from(u16::from_be_bytes([bytes[pos], bytes[pos + 1]]));
        if seg_len < 2 || pos + seg_len > bytes.len() {
            break;
        }
        if matches!(marker, 0xC0..=0xC3) && pos + 7 <= bytes.len() {
            let h = u32::from(u16::from_be_bytes([bytes[pos + 3], bytes[pos + 4]]));
            let w = u32::from(u16::from_be_bytes([bytes[pos + 5], bytes[pos + 6]]));
            return (w > 0 && h > 0).then_some((w, h));
        }
        pos += seg_len;
    }
    None
}

pub(super) fn find_existing_drawing_extent_emu(
    elem: &OoxmlElement,
    depth: usize,
) -> Option<(i64, i64)> {
    if depth > 16 {
        return None;
    }
    if elem.kind == NodeKind::DrawingExtent
        && let (Some(cx), Some(cy)) = (
            elem.attr(&XmlNamespace::None, "cx")
                .and_then(|v| v.parse::<i64>().ok()),
            elem.attr(&XmlNamespace::None, "cy")
                .and_then(|v| v.parse::<i64>().ok()),
        )
        && cx > 0
        && cy > 0
    {
        return Some((cx, cy));
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(found) = find_existing_drawing_extent_emu(ce, depth + 1)
        {
            return Some(found);
        }
    }
    None
}

pub(super) fn resolve_picture_sdt_emu(content: &OoxmlElement, image_bytes: &[u8]) -> (i64, i64) {
    if let Some(dims) = find_existing_drawing_extent_emu(content, 0) {
        return dims;
    }
    if let Some((w_px, h_px)) = probe_raster_px(image_bytes) {
        let mut w = i64::from(w_px).saturating_mul(9_525);
        let mut h = i64::from(h_px).saturating_mul(9_525);
        if w > MAX_PICTURE_EMU || h > MAX_PICTURE_EMU {
            let scale = (MAX_PICTURE_EMU as f64) / (w.max(h) as f64);
            w = ((w as f64) * scale).round() as i64;
            h = ((h as f64) * scale).round() as i64;
        }
        return (w.max(MIN_PICTURE_EMU), h.max(MIN_PICTURE_EMU));
    }
    (DEFAULT_PICTURE_EMU, DEFAULT_PICTURE_EMU)
}

pub(super) fn apply_set_picture_sdt_value(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: PictureSdtValueArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let PictureSdtValueArgs {
        sdt,
        content_idx,
        image_bytes,
        content_type,
        alt_text,
    } = args;
    if let Some(alt) = alt_text
        && !is_valid_xml_text(alt)
    {
        return Err(StoreRejection::InvalidArgs(
            "picture alt_text contains invalid XML 1.0 characters".to_owned(),
        ));
    }
    let (canonical_mime, ext) = validate_image_payload(pkg, content_type, image_bytes)?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let content = sdt.children[content_idx]
        .as_element()
        .ok_or(StoreRejection::NodeNotFound)?;
    let (width_emu, height_emu) = resolve_picture_sdt_emu(content, image_bytes);

    let mut old_rel_ids = Vec::new();
    collect_drawing_rel_ids(content, &mut old_rel_ids);
    let mut deleted = Vec::new();
    for ch in &content.children {
        if let Some(ce) = ch.as_element() {
            collect_subtree_ids(ce, &mut deleted);
        }
    }

    let media_id = allocate_media_part_id(pkg, ext)?;
    let rel_target = relative_media_target(target_part, &media_id);
    ensure_raw_part(pkg, media_id.clone(), canonical_mime, image_bytes.to_vec())
        .map_err(map_store_err)?;
    let rel_id = add_relationship(
        pkg,
        Some(target_part),
        REL_TYPE_IMAGE,
        &rel_target,
        TargetMode::Internal,
    )
    .map_err(map_store_err)?;

    let builder = WmlBuilder::for_part(&part);
    let rels_builder = RelsAttrBuilder::for_part(&part);
    let doc_pr_id = allocate_unique_doc_pr_id(&part);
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
    let pic_name = format!("Picture{doc_pr_id}");
    let doc_pr = build_doc_pr(doc_pr_id, &pic_name, alt_text, alloc);
    let graphic = build_graphic_subtree(
        &PicturePartsArgs {
            doc_pr_id,
            name: &pic_name,
            alt_text,
            width_emu,
            height_emu,
            rel_id: &rel_id,
            rels_builder: &rels_builder,
        },
        alloc,
    );
    let inline = wp_elem(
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
            OoxmlNode::Element(graphic),
        ],
    );
    let drawing = ensure_drawing_ns_bindings(
        &part,
        builder.elem(
            alloc.alloc(),
            NodeKind::Drawing,
            "drawing",
            Vec::new(),
            vec![OoxmlNode::Element(inline)],
        ),
        &rels_builder,
    );
    let run = builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(drawing)],
    );
    let next_content_children = if is_block_level_sdt(&part, index, &sdt, content) {
        let ppr = content
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == NodeKind::Paragraph)
            .and_then(|p| find_ppr(p).map(|(_, prop)| prop));
        let mut p_ch = Vec::with_capacity(2);
        if let Some(prop) = ppr {
            p_ch.push(OoxmlNode::Element(clone_subtree_fresh_ids(prop, alloc)));
        }
        p_ch.push(OoxmlNode::Element(run));
        vec![OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            NodeKind::Paragraph,
            "p",
            Vec::new(),
            p_ch,
        ))]
    } else {
        vec![OoxmlNode::Element(run)]
    };

    let mut next_sdt_children = sdt.children.to_vec();
    if let Some((pr_idx, pr_elem)) = find_sdt_pr(&sdt) {
        next_sdt_children[pr_idx] = OoxmlNode::Element(clear_showing_plc_hdr(pr_elem));
    }
    next_sdt_children[content_idx] =
        OoxmlNode::Element(content.with_children(next_content_children));
    let sdt_id = sdt.id;
    let updated_part =
        replace_element_in_part(&part, index, sdt_id, sdt.with_children(next_sdt_children))?;
    commit_part_to_package(pkg, index, updated_part.clone());

    let mut touched_parts = vec![target_part.clone(), media_id];
    if let Ok(rels_part) = rels_part_for(Some(target_part)) {
        push_unique_part(&mut touched_parts, rels_part);
    }
    for old_rid in old_rel_ids {
        gc_removed_drawing_rel(
            pkg,
            &updated_part,
            target_part,
            &old_rid,
            &mut touched_parts,
        )?;
    }

    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes: vec![sdt_id],
        created_nodes: Vec::new(),
        deleted_nodes: deleted,
        touched_parts,
    })
}

pub(super) fn update_picture_alt_in_elem(
    elem: &Arc<OoxmlElement>,
    alt_text: Option<&str>,
    found_drawing: &mut bool,
) -> Arc<OoxmlElement> {
    if elem.kind == NodeKind::Drawing {
        *found_drawing = true;
    }
    let is_pr = elem.kind == NodeKind::DrawingDocPr
        || (elem.namespace == XmlNamespace::Pic && elem.local_name.as_ref() == "cNvPr");
    let next_attrs = if is_pr {
        match alt_text.map(str::trim).filter(|s| !s.is_empty()) {
            Some(v) => upsert_unprefixed_attr(&elem.attributes, "descr", v.to_owned()),
            None => remove_unprefixed_attr(&elem.attributes, "descr"),
        }
    } else {
        elem.attributes.to_vec()
    };
    let mut child_changed = false;
    let next_children: Vec<OoxmlNode> = elem
        .children
        .iter()
        .map(|c| {
            if let Some(ce) = c.as_element() {
                let updated = update_picture_alt_in_elem(ce, alt_text, found_drawing);
                if !Arc::ptr_eq(&updated, ce) {
                    child_changed = true;
                }
                OoxmlNode::Element(updated)
            } else {
                c.clone()
            }
        })
        .collect();
    if is_pr && next_attrs.as_slice() != elem.attributes.as_ref() {
        let with_attrs = elem.with_attributes(next_attrs);
        if child_changed {
            with_attrs.with_children(next_children)
        } else {
            with_attrs
        }
    } else if child_changed {
        elem.with_children(next_children)
    } else {
        Arc::clone(elem)
    }
}

pub(super) fn apply_set_picture_sdt_alt_text(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    sdt: &Arc<OoxmlElement>,
    content_idx: usize,
    alt_text: Option<&str>,
) -> Result<AppliedOpSummary, StoreRejection> {
    if let Some(alt) = alt_text
        && !is_valid_xml_text(alt)
    {
        return Err(StoreRejection::InvalidArgs(
            "picture alt_text contains invalid XML 1.0 characters".to_owned(),
        ));
    }
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let content = sdt.children[content_idx]
        .as_element()
        .ok_or(StoreRejection::NodeNotFound)?;
    let mut found_drawing = false;
    let updated_content = update_picture_alt_in_elem(content, alt_text, &mut found_drawing);
    if !found_drawing {
        return Err(StoreRejection::InvalidOperation(
            "picture content control does not contain a picture".to_owned(),
        ));
    }
    let mut next_sdt_children = sdt.children.to_vec();
    next_sdt_children[content_idx] = OoxmlNode::Element(updated_content);
    let sdt_id = sdt.id;
    let updated_part =
        replace_element_in_part(&part, index, sdt_id, sdt.with_children(next_sdt_children))?;
    commit_part_to_package(pkg, index, updated_part);
    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![sdt_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn apply_set_content_control_value(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    sdt_id: NodeId,
    value: &ContentControlValue,
    alloc: &mut NodeIdAllocator,
    signature_provider: Option<&dyn OoxmlSignatureProvider>,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let sdt = find_element_indexed(&part, index, sdt_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if sdt.kind != NodeKind::ContentControl {
        return Err(StoreRejection::InvalidOperation(
            "SetContentControlValue target must be a content control".to_owned(),
        ));
    }
    check_signature_sdt_target(&sdt, signature_provider)?;
    if has_revision_ancestor(&part, index, sdt_id) || subtree_has_revision_markup(&sdt) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let anc = ancestor_sdt_lock(&part, index, sdt_id);
    if anc.content_locked || sdt_own_lock_state(&sdt).content_locked {
        return Err(StoreRejection::ContentControlLocked);
    }
    let own_binding = parse_data_binding(&sdt);
    let resolved_binding = if own_binding.is_some() {
        Some(
            resolve_sdt_binding_target(pkg, &part, index, sdt_id)
                .ok_or(StoreRejection::ContentControlLocked)?,
        )
    } else if anc.data_bound {
        if !ancestor_data_bound_sdt_resolvable(pkg, &part, index, sdt_id) {
            return Err(StoreRejection::ContentControlLocked);
        }
        None
    } else {
        None
    };
    let content_idx = sdt_content_index(&sdt).ok_or_else(|| {
        StoreRejection::InvalidOperation("content control is missing sdtContent".to_owned())
    })?;
    let content = sdt.children[content_idx]
        .as_element()
        .ok_or(StoreRejection::NodeNotFound)?;
    if subtree_has_locked_sdt(content) {
        return Err(StoreRejection::ContentControlLocked);
    }

    let pr_pair = find_sdt_pr(&sdt);
    let sdt_type = classify_sdt_type(pr_pair.map(|(_, e)| e));
    let formatted;
    let value = if let ContentControlValue::Text(text) = value
        && let Some(rocx_contracts::FormValidationRule::PostalCode(country)) =
            super::parse_sdt_form_props(&sdt).validation
    {
        formatted = ContentControlValue::Text(country.format(text));
        &formatted
    } else {
        value
    };
    if let ContentControlValue::PictureAltText(alt_text) = value {
        if !matches!(sdt_type, SdtTypeTag::Picture) {
            return Err(StoreRejection::InvalidOperation(
                "ContentControlValue::PictureAltText requires a Picture content control".to_owned(),
            ));
        }
        return apply_set_picture_sdt_alt_text(
            pkg,
            index,
            target_part,
            &sdt,
            content_idx,
            alt_text.as_deref(),
        );
    }
    if let ContentControlValue::Picture {
        image_bytes,
        content_type,
        alt_text,
    } = value
    {
        if !matches!(sdt_type, SdtTypeTag::Picture) {
            return Err(StoreRejection::InvalidOperation(
                "ContentControlValue::Picture requires a Picture content control".to_owned(),
            ));
        }
        return apply_set_picture_sdt_value(
            pkg,
            index,
            target_part,
            PictureSdtValueArgs {
                sdt,
                content_idx,
                image_bytes,
                content_type,
                alt_text: alt_text.as_deref(),
            },
            alloc,
        );
    }

    let builder = WmlBuilder::for_part(&part);
    let mut next_sdt_children = sdt.children.to_vec();
    let mut needs_w14_ns = false;

    let (display_text, allow_newlines, show_ph_after) = match (value, sdt_type) {
        (ContentControlValue::Text(s), SdtTypeTag::PlainText) => {
            let ph = pr_pair.and_then(|(_, pr)| read_placeholder_text(pr));
            if s.is_empty()
                && let Some(ph_text) = ph
            {
                (ph_text, false, true)
            } else {
                (s.clone(), false, false)
            }
        }
        (ContentControlValue::Text(s), SdtTypeTag::RichText) => {
            let ph = pr_pair.and_then(|(_, pr)| read_placeholder_text(pr));
            if s.is_empty()
                && let Some(ph_text) = ph
            {
                (ph_text, true, true)
            } else {
                (s.clone(), true, false)
            }
        }
        (ContentControlValue::Checkbox(checked), SdtTypeTag::Checkbox) => {
            let (pr_idx, pr_elem) = pr_pair.ok_or(StoreRejection::NodeNotFound)?;
            let (updated_pr, glyph) =
                update_checkbox_pr(&clear_showing_plc_hdr(pr_elem), *checked, alloc);
            next_sdt_children[pr_idx] = OoxmlNode::Element(updated_pr);
            needs_w14_ns = true;
            (glyph, false, false)
        }
        (ContentControlValue::ListValue(raw), SdtTypeTag::DropDown { combo_box }) => {
            let (pr_idx, pr_elem) = pr_pair.ok_or(StoreRejection::NodeNotFound)?;
            let disp = resolve_dropdown_display(pr_elem, combo_box, raw)?;
            next_sdt_children[pr_idx] = OoxmlNode::Element(clear_showing_plc_hdr(pr_elem));
            (disp, false, false)
        }
        (
            ContentControlValue::Date {
                full_date,
                display_text,
            },
            SdtTypeTag::Date,
        ) => {
            let (pr_idx, pr_elem) = pr_pair.ok_or(StoreRejection::NodeNotFound)?;
            let updated_pr = update_date_pr_full_date(
                &clear_showing_plc_hdr(pr_elem),
                full_date.as_deref(),
                &builder,
            )?;
            next_sdt_children[pr_idx] = OoxmlNode::Element(updated_pr);
            (display_text.clone(), false, false)
        }
        _ => {
            return Err(StoreRejection::InvalidOperation(
                "ContentControlValue kind does not match content control type".to_owned(),
            ));
        }
    };

    if matches!(value, ContentControlValue::Text(_))
        && let Some((pr_idx, pr_elem)) = pr_pair
    {
        next_sdt_children[pr_idx] = OoxmlNode::Element(set_or_clear_showing_plc_hdr(
            pr_elem,
            show_ph_after,
            &builder,
            alloc,
        ));
    }

    let (updated_content, deleted) = build_updated_sdt_content(
        &part,
        index,
        &SdtContentUpdate {
            sdt: &sdt,
            content,
            value_text: &display_text,
            allow_newlines,
        },
        &builder,
        alloc,
    )?;
    next_sdt_children[content_idx] = OoxmlNode::Element(updated_content);
    let mut updated_sdt = sdt.with_children(next_sdt_children);
    if needs_w14_ns {
        updated_sdt =
            ensure_ns_bindings_if_absent(&part, updated_sdt, &[("w14", XmlNamespace::W14)]);
    }

    let updated_part = replace_element_in_part(&part, index, sdt_id, updated_sdt)?;
    commit_part_to_package(pkg, index, updated_part);

    let mut touched_parts = vec![target_part.clone()];
    if let Some(binding) = resolved_binding {
        let xml_val = bound_xml_string_for_value(value, show_ph_after, &display_text, &binding);
        write_back_and_refresh_siblings(
            pkg,
            index,
            target_part,
            sdt_id,
            &binding,
            &xml_val,
            &mut touched_parts,
        )?;
    }

    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes: vec![sdt_id],
        created_nodes: Vec::new(),
        deleted_nodes: deleted,
        touched_parts,
    })
}
