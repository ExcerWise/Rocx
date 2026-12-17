use super::{
    Arc, CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_FOOTNOTES, DocumentProtectionEdit, HashSet,
    HeaderFooterKind, HeaderFooterType, LifecycleSummary, NodeId, NodeIdAllocator, NodeKind,
    NoteKind, OFFICE_VML_NS, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart,
    PartId, PrefixTag, REL_TYPE_ENDNOTES, REL_TYPE_FOOTNOTES, REL_TYPE_IMAGE, StoreRejection,
    StoryScope, TargetMode, TextWatermarkConfig, WatermarkSpec, WmlBuilder, XmlNamespace,
    add_relationship, apply_create_hf, build_pict_wrapper, collect_sections, ensure_part,
    ensure_raw_part, find_hf_ref, is_conventional_mime, is_part_targeted_by_any_rel, is_ppr,
    map_store_err, part_exists_case_insensitive, part_name_key, push_unique_part, rels_part_for,
    remove_part, remove_relationship, subtree_has_revision_markup, upsert_settings_element,
    validate_non_empty_xml,
};

pub(super) fn is_watermark_shape(elem: &OoxmlElement) -> bool {
    elem.namespace == XmlNamespace::Vml
        && elem.local_name.as_ref() == "shape"
        && elem.attr(&XmlNamespace::None, "id").is_some_and(|id| {
            id.starts_with("PowerPlusWaterMarkObject") || id.starts_with("WordPictureWatermark")
        })
}

pub(super) fn subtree_has_watermark_shape(elem: &OoxmlElement) -> bool {
    if is_watermark_shape(elem) {
        return true;
    }
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|c| subtree_has_watermark_shape(c))
}

pub(super) fn collect_vml_imagedata_rids(elem: &OoxmlElement, out: &mut Vec<String>) {
    if elem.namespace == XmlNamespace::Vml
        && elem.local_name.as_ref() == "imagedata"
        && let Some(rid) = elem.attr(&XmlNamespace::Rels, "id")
    {
        out.push(rid.to_owned());
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_vml_imagedata_rids(ce, out);
        }
    }
}

pub(super) fn part_references_rel_id(elem: &OoxmlElement, rel_id: &str) -> bool {
    if elem
        .attributes
        .iter()
        .any(|a| a.namespace == XmlNamespace::Rels && a.value.as_ref() == rel_id)
    {
        return true;
    }
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|ce| part_references_rel_id(ce, rel_id))
}

pub(super) fn strip_watermarks_from_header(
    pkg: &mut OoxmlPackage,
    header_part_id: &PartId,
    touched_parts: &mut Vec<PartId>,
) -> Result<bool, StoreRejection> {
    let part = pkg
        .part(header_part_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if subtree_has_revision_markup(&part.root) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }

    let mut removed_rids = Vec::new();
    let mut changed = false;
    let mut next_hdr_children = Vec::with_capacity(part.root.children.len());

    for child in &part.root.children {
        let Some(p) = child.as_element() else {
            next_hdr_children.push(child.clone());
            continue;
        };
        if p.kind == NodeKind::Paragraph && subtree_has_watermark_shape(p) {
            let mut kept_runs = Vec::new();
            for pc in &p.children {
                if let Some(r) = pc.as_element()
                    && r.kind == NodeKind::Run
                    && subtree_has_watermark_shape(r)
                {
                    collect_vml_imagedata_rids(r, &mut removed_rids);
                    changed = true;
                    continue;
                }
                kept_runs.push(pc.clone());
            }
            let has_non_ppr = kept_runs
                .iter()
                .any(|n| n.as_element().is_some_and(|e| !is_ppr(e)));
            if has_non_ppr {
                next_hdr_children.push(OoxmlNode::Element(p.with_children(kept_runs)));
            }
        } else {
            next_hdr_children.push(child.clone());
        }
    }

    if !changed {
        return Ok(false);
    }

    let has_para = next_hdr_children.iter().any(|n| {
        n.as_element()
            .is_some_and(|e| e.kind == NodeKind::Paragraph)
    });
    if !has_para {
        let builder = WmlBuilder::for_part(&part);
        let mut alloc = NodeIdAllocator::from_part(&part);
        next_hdr_children.push(OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            NodeKind::Paragraph,
            "p",
            Vec::new(),
            Vec::new(),
        )));
    }

    let updated = OoxmlPart {
        part_id: part.part_id,
        content_type: part.content_type,
        root: part.root.with_children(next_hdr_children),
    };
    let updated_root = Arc::clone(&updated.root);
    ensure_part(pkg, updated).map_err(map_store_err)?;
    push_unique_part(touched_parts, header_part_id.clone());

    for rid in removed_rids {
        if part_references_rel_id(&updated_root, &rid) {
            continue;
        }
        let target_media = pkg
            .relationships()
            .find_by_id(Some(header_part_id), &rid)
            .and_then(|r| {
                (r.target_mode == TargetMode::Internal).then(|| r.resolved_target.clone())
            })
            .flatten();
        if remove_relationship(pkg, Some(header_part_id), &rid)
            .map_err(map_store_err)?
            .is_some()
            && let Ok(hf_rels) = rels_part_for(Some(header_part_id))
        {
            push_unique_part(touched_parts, hf_rels);
        }
        if let Some(media_id) = target_media
            && !is_part_targeted_by_any_rel(pkg, &media_id)
            && remove_part(pkg, &media_id).map_err(map_store_err)?
        {
            push_unique_part(touched_parts, media_id);
        }
    }
    Ok(true)
}

pub(super) fn validate_watermark_font(font: &str) -> Result<(), StoreRejection> {
    validate_non_empty_xml("watermark font_family", font)?;
    if font.contains(['"', '\'', ';', '<', '>', '&', ':', '{', '}']) {
        return Err(StoreRejection::InvalidArgs(
            "watermark font_family contains disallowed CSS characters".to_owned(),
        ));
    }
    Ok(())
}

pub(super) fn normalize_watermark_color(raw: &str) -> Result<String, StoreRejection> {
    let trimmed = raw.strip_prefix('#').unwrap_or(raw);
    if trimmed.len() == 6 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(trimmed.to_ascii_uppercase())
    } else {
        Err(StoreRejection::InvalidArgs(format!(
            "watermark color_hex `{raw}` must be 6 hex digits"
        )))
    }
}

pub(super) fn vml_elem(
    alloc: &mut NodeIdAllocator,
    local_name: &str,
    attrs: Vec<OoxmlAttribute>,
    children: Vec<OoxmlNode>,
) -> Arc<OoxmlElement> {
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::V,
        namespace: XmlNamespace::Vml,
        local_name: Arc::from(local_name),
        meta: None,
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

pub(super) fn office_attr(local_name: &str, value: &str) -> OoxmlAttribute {
    OoxmlAttribute::new(
        XmlNamespace::from_uri(OFFICE_VML_NS),
        local_name,
        Some(Arc::from("o")),
        value,
    )
}

pub(super) fn build_text_watermark_paragraph(
    header_part: &OoxmlPart,
    cfg: &TextWatermarkConfig<'_>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let shapetype = vml_elem(
        alloc,
        "shapetype",
        vec![
            OoxmlAttribute::unprefixed("id", "_x0000_t136"),
            OoxmlAttribute::unprefixed("coordsize", "21600,21600"),
            office_attr("spt", "136"),
            OoxmlAttribute::unprefixed("adj", "10800"),
            OoxmlAttribute::unprefixed("path", "m@7,l@8,m@5,21600l@6,21600e"),
        ],
        Vec::new(),
    );

    let rot = if cfg.diagonal { ";rotation:315" } else { "" };
    let shape_style = format!(
        "position:absolute;margin-left:0;margin-top:0;width:468pt;height:117pt{rot};z-index:-251657216;mso-position-horizontal:center;mso-position-horizontal-relative:margin;mso-position-vertical:center;mso-position-vertical-relative:margin"
    );
    let fill_opacity = if cfg.semitransparent { ".5" } else { "1" };
    let v_fill = vml_elem(
        alloc,
        "fill",
        vec![OoxmlAttribute::unprefixed("opacity", fill_opacity)],
        Vec::new(),
    );
    let textpath = vml_elem(
        alloc,
        "textpath",
        vec![
            OoxmlAttribute::unprefixed(
                "style",
                format!("font-family:\"{}\";font-size:1pt", cfg.font),
            ),
            OoxmlAttribute::unprefixed("string", cfg.text),
        ],
        Vec::new(),
    );
    let shape = vml_elem(
        alloc,
        "shape",
        vec![
            OoxmlAttribute::unprefixed("id", "PowerPlusWaterMarkObject1"),
            office_attr("spid", "_x0000_s2049"),
            OoxmlAttribute::unprefixed("type", "#_x0000_t136"),
            OoxmlAttribute::unprefixed("style", shape_style),
            office_attr("allowincell", "f"),
            OoxmlAttribute::unprefixed("fillcolor", format!("#{}", cfg.color)),
            OoxmlAttribute::unprefixed("stroked", "f"),
        ],
        vec![OoxmlNode::Element(v_fill), OoxmlNode::Element(textpath)],
    );

    let pict = build_pict_wrapper(
        header_part,
        builder,
        alloc,
        false,
        vec![OoxmlNode::Element(shapetype), OoxmlNode::Element(shape)],
    );
    let no_proof = builder.generic_wml(alloc.alloc(), "noProof", Vec::new(), Vec::new());
    let rpr = builder.elem(
        alloc.alloc(),
        NodeKind::RunProperties,
        "rPr",
        Vec::new(),
        vec![OoxmlNode::Element(no_proof)],
    );
    let run = builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(rpr), OoxmlNode::Element(pict)],
    );
    builder.elem(
        alloc.alloc(),
        NodeKind::Paragraph,
        "p",
        Vec::new(),
        vec![OoxmlNode::Element(run)],
    )
}

pub(super) fn extension_for_image_mime(content_type: &str) -> &'static str {
    let essence = content_type
        .split_once(';')
        .map_or(content_type, |(h, _)| h)
        .trim();
    if essence.eq_ignore_ascii_case("image/png") {
        "png"
    } else if essence.eq_ignore_ascii_case("image/jpeg")
        || essence.eq_ignore_ascii_case("image/jpg")
    {
        "jpg"
    } else if essence.eq_ignore_ascii_case("image/gif") {
        "gif"
    } else if essence.eq_ignore_ascii_case("image/bmp") {
        "bmp"
    } else if essence.eq_ignore_ascii_case("image/tiff") {
        "tiff"
    } else if essence.eq_ignore_ascii_case("image/webp") {
        "webp"
    } else if essence.eq_ignore_ascii_case("image/jxl") {
        "jxl"
    } else if essence.eq_ignore_ascii_case("image/svg+xml") {
        "svg"
    } else {
        "bin"
    }
}

pub(super) fn allocate_media_part_id(
    pkg: &OoxmlPackage,
    ext: &str,
) -> Result<PartId, StoreRejection> {
    for idx in 1u32..10_000 {
        let name = format!("word/media/image{idx}.{ext}");
        if !part_exists_case_insensitive(pkg, &name) {
            return PartId::new(name).map_err(|e| StoreRejection::InvalidOperation(e.to_string()));
        }
    }
    Err(StoreRejection::InvalidOperation(
        "exhausted media part names".to_owned(),
    ))
}

pub(super) fn format_watermark_pt(pt: f64) -> String {
    let rounded = (pt * 100.0).round() / 100.0;
    let formatted = format!("{rounded:.2}");
    formatted
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

pub(super) fn build_picture_watermark_paragraph(
    header_part: &OoxmlPart,
    img_rid: &str,
    washout: bool,
    scale_pct: Option<u16>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let dim_pt = match scale_pct {
        None => "468".to_owned(),
        Some(pct) => format_watermark_pt(468.0 * f64::from(pct) / 100.0),
    };
    let shape_style = format!(
        "position:absolute;margin-left:0;margin-top:0;width:{dim_pt}pt;height:{dim_pt}pt;z-index:-251656192;mso-position-horizontal:center;mso-position-horizontal-relative:margin;mso-position-vertical:center;mso-position-vertical-relative:margin"
    );
    let shapetype = vml_elem(
        alloc,
        "shapetype",
        vec![
            OoxmlAttribute::unprefixed("id", "_x0000_t75"),
            OoxmlAttribute::unprefixed("coordsize", "21600,21600"),
            office_attr("spt", "75"),
            office_attr("preferrelative", "t"),
            OoxmlAttribute::unprefixed("path", "m@4@5l@4@11@9@11@9@5xe"),
            OoxmlAttribute::unprefixed("filled", "f"),
            OoxmlAttribute::unprefixed("stroked", "f"),
        ],
        Vec::new(),
    );
    let mut img_attrs = vec![
        OoxmlAttribute::new(XmlNamespace::Rels, "id", Some(Arc::from("r")), img_rid),
        office_attr("title", ""),
    ];
    if washout {
        img_attrs.push(OoxmlAttribute::unprefixed("gain", "19661f"));
        img_attrs.push(OoxmlAttribute::unprefixed("blacklevel", "22938f"));
    }
    let imagedata = vml_elem(alloc, "imagedata", img_attrs, Vec::new());
    let shape = vml_elem(
        alloc,
        "shape",
        vec![
            OoxmlAttribute::unprefixed("id", "WordPictureWatermark1"),
            office_attr("spid", "_x0000_s2050"),
            OoxmlAttribute::unprefixed("type", "#_x0000_t75"),
            OoxmlAttribute::unprefixed("style", shape_style),
            office_attr("allowincell", "f"),
        ],
        vec![OoxmlNode::Element(imagedata)],
    );
    let pict = build_pict_wrapper(
        header_part,
        builder,
        alloc,
        true,
        vec![OoxmlNode::Element(shapetype), OoxmlNode::Element(shape)],
    );
    let no_proof = builder.generic_wml(alloc.alloc(), "noProof", Vec::new(), Vec::new());
    let rpr = builder.elem(
        alloc.alloc(),
        NodeKind::RunProperties,
        "rPr",
        Vec::new(),
        vec![OoxmlNode::Element(no_proof)],
    );
    let run = builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(rpr), OoxmlNode::Element(pict)],
    );
    builder.elem(
        alloc.alloc(),
        NodeKind::Paragraph,
        "p",
        Vec::new(),
        vec![OoxmlNode::Element(run)],
    )
}

pub(super) fn ensure_default_header_for_section(
    pkg: &mut OoxmlPackage,
    section_index: usize,
    touched_parts: &mut Vec<PartId>,
) -> Result<PartId, StoreRejection> {
    let main_id = pkg.main_part_id().clone();
    let sections = collect_sections(pkg.main_part())?;
    let loc = sections
        .get(section_index)
        .ok_or(StoreRejection::OutOfBounds)?;
    if let Some(sect) = loc.sect()
        && let Some(href) = find_hf_ref(sect, HeaderFooterKind::Header, HeaderFooterType::Default)
        && let Some(rid) = href.attr(&XmlNamespace::Rels, "id")
        && let Some(rel) = pkg.relationships().find_by_id(Some(&main_id), rid)
        && rel.target_mode == TargetMode::Internal
        && let Some(target) = &rel.resolved_target
        && pkg.part(target).is_some()
    {
        return Ok(target.clone());
    }

    let summary = apply_create_hf(
        pkg,
        section_index,
        HeaderFooterKind::Header,
        HeaderFooterType::Default,
    )?;
    for p in summary.touched_parts {
        push_unique_part(touched_parts, p);
    }
    let sections_after = collect_sections(pkg.main_part())?;
    let rid = sections_after[section_index]
        .sect()
        .and_then(|s| find_hf_ref(s, HeaderFooterKind::Header, HeaderFooterType::Default))
        .and_then(|r| r.attr(&XmlNamespace::Rels, "id"))
        .ok_or(StoreRejection::NodeNotFound)?;
    pkg.relationships()
        .find_by_id(Some(&main_id), rid)
        .and_then(|r| r.resolved_target.clone())
        .ok_or(StoreRejection::NodeNotFound)
}

pub(super) fn apply_set_watermark(
    pkg: &mut OoxmlPackage,
    spec: &WatermarkSpec,
    section_index: Option<usize>,
) -> Result<LifecycleSummary, StoreRejection> {
    match spec {
        WatermarkSpec::None => {}
        WatermarkSpec::Text {
            text,
            font_family,
            color_hex,
            ..
        } => {
            validate_non_empty_xml("watermark text", text)?;
            if let Some(font) = font_family {
                validate_watermark_font(font)?;
            }
            if let Some(color) = color_hex {
                let _ = normalize_watermark_color(color)?;
            }
        }
        WatermarkSpec::Picture {
            image_bytes,
            content_type,
            scale_pct,
            ..
        } => {
            if image_bytes.is_empty() {
                return Err(StoreRejection::InvalidArgs(
                    "picture watermark image_bytes cannot be empty".to_owned(),
                ));
            }
            if let Some(pct) = scale_pct
                && !(10..=500).contains(pct)
            {
                return Err(StoreRejection::InvalidArgs(format!(
                    "picture watermark scale_pct `{pct}` must be within 10..=500"
                )));
            }
            let essence = content_type
                .split_once(';')
                .map_or(content_type.as_str(), |(h, _)| h)
                .trim();
            if !essence.to_ascii_lowercase().starts_with("image/")
                || !is_conventional_mime(content_type)
            {
                return Err(StoreRejection::InvalidArgs(format!(
                    "unsupported watermark image content_type `{content_type}`"
                )));
            }
        }
    }

    let total_sections = collect_sections(pkg.main_part())?.len();
    let target_sections: Vec<usize> = match section_index {
        Some(idx) => {
            if idx >= total_sections {
                return Err(StoreRejection::OutOfBounds);
            }
            vec![idx]
        }
        None => {
            let main_id = pkg.main_part_id().clone();
            let sections = collect_sections(pkg.main_part())?;
            let mut indices = vec![0];
            for (idx, loc) in sections.iter().enumerate().skip(1) {
                if let Some(sect) = loc.sect()
                    && let Some(href) =
                        find_hf_ref(sect, HeaderFooterKind::Header, HeaderFooterType::Default)
                    && let Some(rid) = href.attr(&XmlNamespace::Rels, "id")
                    && pkg
                        .relationships()
                        .find_by_id(Some(&main_id), rid)
                        .is_some()
                {
                    indices.push(idx);
                }
            }
            indices
        }
    };

    let mut touched = Vec::new();
    if matches!(spec, WatermarkSpec::None) {
        let main_id = pkg.main_part_id().clone();
        let sections = collect_sections(pkg.main_part())?;
        let mut seen_parts = HashSet::new();
        for idx in target_sections {
            if let Some(sect) = sections[idx].sect()
                && let Some(href) =
                    find_hf_ref(sect, HeaderFooterKind::Header, HeaderFooterType::Default)
                && let Some(rid) = href.attr(&XmlNamespace::Rels, "id")
                && let Some(rel) = pkg.relationships().find_by_id(Some(&main_id), rid)
                && let Some(target) = rel.resolved_target.clone()
                && seen_parts.insert(part_name_key(target.as_str()))
            {
                let _ = strip_watermarks_from_header(pkg, &target, &mut touched)?;
            }
        }
        return Ok(LifecycleSummary {
            story: StoryScope::Body,
            dirty_nodes: Vec::new(),
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: touched,
        });
    }

    let mut header_targets = Vec::new();
    let mut seen_parts = HashSet::new();
    for idx in target_sections {
        let hdr_id = ensure_default_header_for_section(pkg, idx, &mut touched)?;
        if seen_parts.insert(part_name_key(hdr_id.as_str())) {
            header_targets.push(hdr_id);
        }
    }

    for hdr_id in header_targets {
        let _ = strip_watermarks_from_header(pkg, &hdr_id, &mut touched)?;
        let hdr_part = pkg
            .part(&hdr_id)
            .ok_or(StoreRejection::NodeNotFound)?
            .clone();
        let builder = WmlBuilder::for_part(&hdr_part);
        let mut alloc = NodeIdAllocator::from_part(&hdr_part);

        let wm_para = match spec {
            WatermarkSpec::None => unreachable!(),
            WatermarkSpec::Text {
                text,
                font_family,
                color_hex,
                diagonal,
                semitransparent,
            } => {
                let font = font_family.as_deref().unwrap_or("Calibri");
                let color = match color_hex {
                    Some(c) => normalize_watermark_color(c)?,
                    None => "C0C0C0".to_owned(),
                };
                build_text_watermark_paragraph(
                    &hdr_part,
                    &TextWatermarkConfig {
                        text,
                        font,
                        color: &color,
                        diagonal: *diagonal,
                        semitransparent: *semitransparent,
                    },
                    &builder,
                    &mut alloc,
                )
            }
            WatermarkSpec::Picture {
                image_bytes,
                content_type,
                washout,
                scale_pct,
            } => {
                let ext = extension_for_image_mime(content_type);
                let media_id = allocate_media_part_id(pkg, ext)?;
                ensure_raw_part(pkg, media_id.clone(), content_type, image_bytes.clone())
                    .map_err(map_store_err)?;
                push_unique_part(&mut touched, media_id.clone());
                let rel_target = format!("../{}", media_id.as_str());
                let img_rid = add_relationship(
                    pkg,
                    Some(&hdr_id),
                    REL_TYPE_IMAGE,
                    &rel_target,
                    TargetMode::Internal,
                )
                .map_err(map_store_err)?;
                if let Ok(hf_rels) = rels_part_for(Some(&hdr_id)) {
                    push_unique_part(&mut touched, hf_rels);
                }
                build_picture_watermark_paragraph(
                    &hdr_part, &img_rid, *washout, *scale_pct, &builder, &mut alloc,
                )
            }
        };

        let mut next_children = Vec::with_capacity(hdr_part.root.children.len() + 1);
        next_children.push(OoxmlNode::Element(wm_para));
        next_children.extend(hdr_part.root.children.iter().cloned());
        let updated_hdr = OoxmlPart {
            part_id: hdr_part.part_id,
            content_type: hdr_part.content_type,
            root: hdr_part.root.with_children(next_children),
        };
        ensure_part(pkg, updated_hdr).map_err(map_store_err)?;
        push_unique_part(&mut touched, hdr_id);
    }

    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: touched,
    })
}

pub(super) fn apply_set_document_protection(
    pkg: &mut OoxmlPackage,
    edit: DocumentProtectionEdit,
    enforced: bool,
    formatting_restrictions: Option<bool>,
) -> Result<LifecycleSummary, StoreRejection> {
    if edit == DocumentProtectionEdit::None && enforced {
        return Err(StoreRejection::InvalidArgs(
            "enforced protection requires an edit mode other than None".to_owned(),
        ));
    }

    let outcome = if edit == DocumentProtectionEdit::None {
        upsert_settings_element(pkg, "documentProtection", None).map_err(map_store_err)?
    } else {
        let mut attrs = vec![
            OoxmlAttribute::wml("edit", edit.as_wml_str()),
            OoxmlAttribute::wml("enforcement", if enforced { "1" } else { "0" }),
        ];
        if let Some(fmt) = formatting_restrictions {
            attrs.push(OoxmlAttribute::wml(
                "formatting",
                if fmt { "1" } else { "0" },
            ));
        }
        let elem = OoxmlElement {
            id: NodeId(1),
            kind: NodeKind::Generic,
            prefix_tag: PrefixTag::W,
            namespace: XmlNamespace::Wml,
            local_name: Arc::from("documentProtection"),
            meta: None,
            attributes: attrs.into_boxed_slice(),
            children: Box::new([]),
        };
        upsert_settings_element(pkg, "documentProtection", Some(elem)).map_err(map_store_err)?
    };

    let mut touched = Vec::new();
    if let Some(sp) = outcome.settings_part_id {
        push_unique_part(&mut touched, sp);
    }
    if let Some(rp) = outcome.rels_part_id {
        push_unique_part(&mut touched, rp);
    }

    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: touched,
    })
}

pub(super) fn note_part_meta(
    note_kind: NoteKind,
) -> (&'static str, &'static str, &'static str, &'static str) {
    match note_kind {
        NoteKind::Footnote => (
            "word/footnotes.xml",
            CONTENT_TYPE_FOOTNOTES,
            REL_TYPE_FOOTNOTES,
            "footnotes.xml",
        ),
        NoteKind::Endnote => (
            "word/endnotes.xml",
            CONTENT_TYPE_ENDNOTES,
            REL_TYPE_ENDNOTES,
            "endnotes.xml",
        ),
    }
}

pub(super) fn note_element_names(
    note_kind: NoteKind,
) -> (&'static str, &'static str, &'static str, &'static str) {
    match note_kind {
        NoteKind::Footnote => ("footnotes", "footnote", "footnoteReference", "footnoteRef"),
        NoteKind::Endnote => ("endnotes", "endnote", "endnoteReference", "endnoteRef"),
    }
}
