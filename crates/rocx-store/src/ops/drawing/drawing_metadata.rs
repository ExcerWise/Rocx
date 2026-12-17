use super::{
    AppliedOpSummary, Arc, DrawingMetadataArgs, DrawingTransformArgs, ElementMeta,
    HyperlinkUpdateCtx, ImageColorMode, ImageEffectsSpec, ImpactClass, NamespaceBinding, NodeId,
    NodeIdAllocator, NodeKind, OPACITY_SCALE_MAX, OoxmlAttribute, OoxmlElement, OoxmlNode,
    OoxmlPackage, PartId, PartIndex, PrefixTag, ROCX_EXT_NS, ROCX_IMAGE_ADJUST_EXT_URI,
    RelsAttrBuilder, StoreRejection, XmlNamespace, a_elem, allocate_unique_doc_pr_id,
    apply_pr_metadata_attrs, commit_part_to_package, ensure_drawing_ns_bindings, is_dml_named,
    is_sp_pr_elem, is_valid_xml_text, maybe_gc_hyperlink_rel, parse_i64_bytes,
    replace_element_in_part, require_editable_drawing, sanitize_hyperlink_url, unprefixed_attr,
    update_cnv_pr_metadata, update_doc_pr_hyperlink, update_ext_lst_decorative,
    upsert_unprefixed_attr, validate_non_empty_xml, wp_elem,
};

pub(super) fn apply_set_drawing_metadata(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: &DrawingMetadataArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let drawing_id = args.drawing_id;
    if let Some(n) = args.name {
        validate_non_empty_xml("drawing name", n)?;
    }
    if let Some(Some(alt)) = args.alt_text
        && !is_valid_xml_text(alt)
    {
        return Err(StoreRejection::InvalidArgs(
            "drawing alt_text contains invalid XML 1.0 characters".to_owned(),
        ));
    }
    if let Some(Some(t)) = args.title
        && !is_valid_xml_text(t)
    {
        return Err(StoreRejection::InvalidArgs(
            "drawing title contains invalid XML 1.0 characters".to_owned(),
        ));
    }
    let clean_url = match args.hyperlink {
        Some(Some(raw)) => Some(Some(sanitize_hyperlink_url(raw).ok_or_else(|| {
            StoreRejection::InvalidArgs(format!("disallowed drawing hyperlink URL `{raw}`"))
        })?)),
        Some(None) => Some(None),
        None => None,
    };

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let drawing = require_editable_drawing(&part, index, drawing_id)?;
    let rels_builder = RelsAttrBuilder::for_part(&part);

    let mut touched_parts = vec![target_part.clone()];
    let mut old_rid_to_gc: Option<String> = None;
    let mut impact = ImpactClass::ParagraphLocal;

    let mut next_top = Vec::with_capacity(drawing.children.len());
    for top in &drawing.children {
        let Some(anchor) = top.as_element() else {
            next_top.push(top.clone());
            continue;
        };
        if !matches!(
            anchor.kind,
            NodeKind::InlineDrawing | NodeKind::AnchoredDrawing
        ) {
            next_top.push(top.clone());
            continue;
        }
        let mut next_anchor_ch = Vec::with_capacity(anchor.children.len() + 1);
        let mut seen_doc_pr = false;
        for ch in &anchor.children {
            let Some(ce) = ch.as_element() else {
                next_anchor_ch.push(ch.clone());
                continue;
            };
            if ce.kind == NodeKind::DrawingDocPr {
                seen_doc_pr = true;
                let attrs =
                    apply_pr_metadata_attrs(&ce.attributes, args.name, args.alt_text, args.title);
                let mut dp_children = ce.children.to_vec();
                if let Some(ref url_action) = clean_url {
                    let mut hctx = HyperlinkUpdateCtx {
                        pkg,
                        target_part,
                        rels_builder: &rels_builder,
                        alloc,
                        touched_parts: &mut touched_parts,
                        old_rid_to_gc: &mut old_rid_to_gc,
                        impact: &mut impact,
                    };
                    dp_children = update_doc_pr_hyperlink(dp_children, url_action, &mut hctx)?;
                }
                if let Some(flag) = args.decorative {
                    dp_children = update_ext_lst_decorative(dp_children, flag, alloc);
                }
                let updated_dp = Arc::new(OoxmlElement {
                    id: ce.id,
                    kind: ce.kind,
                    prefix_tag: ce.prefix_tag,
                    namespace: ce.namespace.clone(),
                    local_name: Arc::clone(&ce.local_name),
                    meta: ce.meta.clone(),
                    attributes: attrs.into_boxed_slice(),
                    children: dp_children.into_boxed_slice(),
                });
                next_anchor_ch.push(OoxmlNode::Element(updated_dp));
            } else if ce.kind == NodeKind::DrawingGraphic {
                next_anchor_ch.push(OoxmlNode::Element(update_cnv_pr_metadata(ce, args, alloc)));
            } else {
                next_anchor_ch.push(ch.clone());
            }
        }
        if !seen_doc_pr {
            let mut attrs = vec![
                unprefixed_attr("id", allocate_unique_doc_pr_id(&part).to_string()),
                unprefixed_attr("name", args.name.unwrap_or("Picture")),
            ];
            if let Some(Some(v)) = args.alt_text {
                attrs.push(unprefixed_attr("descr", v.as_str()));
            }
            if let Some(Some(v)) = args.title {
                attrs.push(unprefixed_attr("title", v.as_str()));
            }
            let dp_children = if args.decorative == Some(true) {
                update_ext_lst_decorative(Vec::new(), true, alloc)
            } else {
                Vec::new()
            };
            let dp = wp_elem(alloc, NodeKind::DrawingDocPr, "docPr", attrs, dp_children);
            let insert_at = next_anchor_ch
                .iter()
                .position(|c| {
                    c.as_element()
                        .is_some_and(|e| e.kind == NodeKind::DrawingGraphic)
                })
                .unwrap_or(next_anchor_ch.len());
            next_anchor_ch.insert(insert_at, OoxmlNode::Element(dp));
        }
        next_top.push(OoxmlNode::Element(anchor.with_children(next_anchor_ch)));
    }

    let updated_drawing =
        ensure_drawing_ns_bindings(&part, drawing.with_children(next_top), &rels_builder);
    let updated_part = replace_element_in_part(&part, index, drawing_id, updated_drawing)?;
    if let Some(ref old_rid) = old_rid_to_gc {
        maybe_gc_hyperlink_rel(pkg, &updated_part, target_part, old_rid, &mut touched_parts)?;
        if touched_parts.len() > 1 {
            impact = ImpactClass::Global;
        }
    }
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact,
        dirty_nodes: vec![drawing_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

pub(super) fn update_picture_xfrm_transform(
    elem: &Arc<OoxmlElement>,
    rotation_60k: Option<i32>,
    flip_h: Option<bool>,
    flip_v: Option<bool>,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    if is_sp_pr_elem(elem) {
        let mut children = elem.children.to_vec();
        let xfrm_idx = children.iter().position(|c| {
            c.as_element()
                .is_some_and(|e| e.kind == NodeKind::PictureTransform || is_dml_named(e, "xfrm"))
        });
        let xfrm_kind = if elem.kind == NodeKind::PictureShapeProperties {
            NodeKind::PictureTransform
        } else {
            NodeKind::Generic
        };
        let apply_attrs = |prev_attrs: &[OoxmlAttribute]| {
            let mut attrs = prev_attrs.to_vec();
            if let Some(rot) = rotation_60k {
                attrs = upsert_unprefixed_attr(&attrs, "rot", rot.to_string());
            }
            if let Some(fh) = flip_h {
                attrs =
                    upsert_unprefixed_attr(&attrs, "flipH", if fh { "1" } else { "0" }.to_owned());
            }
            if let Some(fv) = flip_v {
                attrs =
                    upsert_unprefixed_attr(&attrs, "flipV", if fv { "1" } else { "0" }.to_owned());
            }
            attrs
        };
        if let Some(idx) = xfrm_idx
            && let Some(xfrm) = children[idx].as_element()
        {
            let attrs = apply_attrs(&xfrm.attributes);
            children[idx] = OoxmlNode::Element(xfrm.with_attributes(attrs));
        } else {
            let attrs = apply_attrs(&[]);
            children.insert(
                0,
                OoxmlNode::Element(a_elem(alloc, xfrm_kind, "xfrm", attrs, Vec::new())),
            );
        }
        return elem.with_children(children);
    }
    let mut changed = false;
    let next: Vec<OoxmlNode> = elem
        .children
        .iter()
        .map(|c| {
            if let Some(ce) = c.as_element() {
                let updated =
                    update_picture_xfrm_transform(ce, rotation_60k, flip_h, flip_v, alloc);
                if !Arc::ptr_eq(&updated, ce) {
                    changed = true;
                }
                OoxmlNode::Element(updated)
            } else {
                c.clone()
            }
        })
        .collect();
    if changed {
        elem.with_children(next)
    } else {
        Arc::clone(elem)
    }
}

pub(super) fn apply_transform_drawing(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: DrawingTransformArgs,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let drawing = require_editable_drawing(&part, index, args.drawing_id)?;
    let updated_drawing =
        update_picture_xfrm_transform(&drawing, args.rotation_60k, args.flip_h, args.flip_v, alloc);
    let updated_part = replace_element_in_part(&part, index, args.drawing_id, updated_drawing)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![args.drawing_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn update_blip_opacity(
    elem: &Arc<OoxmlElement>,
    opacity_pct_1000: i32,
    alloc: &mut NodeIdAllocator,
) -> (Arc<OoxmlElement>, bool) {
    if elem.kind == NodeKind::PictureBlip {
        let mut children: Vec<OoxmlNode> = elem
            .children
            .iter()
            .filter(|c| {
                c.as_element().is_none_or(|e| {
                    !(e.namespace == XmlNamespace::DrawingMl
                        && e.local_name.as_ref() == "alphaModFix")
                })
            })
            .cloned()
            .collect();
        if opacity_pct_1000 < OPACITY_SCALE_MAX {
            let alpha_el = a_elem(
                alloc,
                NodeKind::Generic,
                "alphaModFix",
                vec![unprefixed_attr("amt", opacity_pct_1000.to_string())],
                Vec::new(),
            );
            let insert_at = children
                .iter()
                .position(|c| {
                    c.as_element().is_some_and(|e| {
                        e.namespace == XmlNamespace::DrawingMl && e.local_name.as_ref() == "extLst"
                    })
                })
                .unwrap_or(children.len());
            children.insert(insert_at, OoxmlNode::Element(alpha_el));
        }
        return (elem.with_children(children), true);
    }

    let mut found_blip = false;
    let mut changed = false;
    let next: Vec<OoxmlNode> = elem
        .children
        .iter()
        .map(|c| {
            if let Some(ce) = c.as_element() {
                let (updated, child_found) = update_blip_opacity(ce, opacity_pct_1000, alloc);
                if child_found {
                    found_blip = true;
                }
                if !Arc::ptr_eq(&updated, ce) {
                    changed = true;
                }
                OoxmlNode::Element(updated)
            } else {
                c.clone()
            }
        })
        .collect();
    if changed {
        (elem.with_children(next), found_blip)
    } else {
        (Arc::clone(elem), found_blip)
    }
}

pub(super) fn apply_set_drawing_opacity(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    drawing_id: NodeId,
    opacity_pct_1000: i32,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if !(0..=OPACITY_SCALE_MAX).contains(&opacity_pct_1000) {
        return Err(StoreRejection::InvalidArgs(format!(
            "opacity_pct_1000 {opacity_pct_1000} must be in 0..={OPACITY_SCALE_MAX}"
        )));
    }
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let drawing = require_editable_drawing(&part, index, drawing_id)?;
    let (updated_drawing, found_blip) = update_blip_opacity(&drawing, opacity_pct_1000, alloc);
    if !found_blip {
        return Err(StoreRejection::InvalidOperation(
            "drawing does not contain a picture blip".to_owned(),
        ));
    }
    let updated_part = replace_element_in_part(&part, index, drawing_id, updated_drawing)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![drawing_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn apply_set_drawing_behind_doc(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    drawing_id: NodeId,
    behind_doc: bool,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let drawing = require_editable_drawing(&part, index, drawing_id)?;

    let mut found_anchor = false;
    let next_top: Vec<OoxmlNode> = drawing
        .children
        .iter()
        .map(|c| {
            let Some(anchor) = c.as_element() else {
                return c.clone();
            };
            if anchor.kind == NodeKind::AnchoredDrawing {
                found_anchor = true;
                let attrs = upsert_unprefixed_attr(
                    &anchor.attributes,
                    "behindDoc",
                    if behind_doc { "1" } else { "0" }.to_owned(),
                );
                OoxmlNode::Element(anchor.with_attributes(attrs))
            } else {
                c.clone()
            }
        })
        .collect();
    if !found_anchor {
        return Err(StoreRejection::InvalidOperation(
            "cannot set behindDoc on inline drawing".to_owned(),
        ));
    }

    let updated_part =
        replace_element_in_part(&part, index, drawing_id, drawing.with_children(next_top))?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![drawing_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn find_first_blip(root: &OoxmlElement) -> Option<&OoxmlElement> {
    let mut stack = vec![root];
    while let Some(elem) = stack.pop() {
        if elem.kind == NodeKind::PictureBlip
            || (elem.namespace == XmlNamespace::DrawingMl && elem.local_name.as_ref() == "blip")
        {
            return Some(elem);
        }
        for child in elem.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push(ce);
            }
        }
    }
    None
}

pub(super) fn parse_drawingml_pct_1000(raw: &str) -> Option<i32> {
    let trimmed = raw.trim();
    if let Some(pct_str) = trimmed.strip_suffix('%') {
        let val = pct_str.trim().parse::<f64>().ok()?;
        if !val.is_finite() {
            return None;
        }
        return Some((val * 1000.0).round().clamp(-100_000.0, 100_000.0) as i32);
    }
    parse_i64_bytes(trimmed.as_bytes()).map(|v| v.clamp(-100_000, 100_000) as i32)
}

pub(super) fn read_rocx_image_adjust_ext(
    ext_lst: &OoxmlElement,
    out: &mut ImageEffectsSpec,
    has_custom_lum: &mut bool,
) {
    for ext_node in &ext_lst.children {
        let Some(ext) = ext_node.as_element() else {
            continue;
        };
        if ext.namespace != XmlNamespace::DrawingMl
            || ext.local_name.as_ref() != "ext"
            || ext.attr(&XmlNamespace::None, "uri") != Some(ROCX_IMAGE_ADJUST_EXT_URI)
        {
            continue;
        }
        for adj_node in &ext.children {
            let Some(adj) = adj_node.as_element() else {
                continue;
            };
            if adj.local_name.as_ref() != "imageAdjust" {
                continue;
            }
            if let Some(mode_raw) = adj.attr(&XmlNamespace::None, "colorMode")
                && let Some(mode) = ImageColorMode::from_id_str(mode_raw)
            {
                out.color_mode = mode;
            }
            if matches!(
                adj.attr(&XmlNamespace::None, "customLum").map(str::trim),
                Some("1" | "true")
            ) {
                *has_custom_lum = true;
            }
            if let Some(g_raw) = adj.attr(&XmlNamespace::None, "gamma")
                && let Ok(g) = g_raw.trim().parse::<f32>()
                && g.is_finite()
                && (ImageEffectsSpec::MIN_GAMMA..=ImageEffectsSpec::MAX_GAMMA).contains(&g)
            {
                out.gamma = g;
            }
            for (attr_name, slot) in [
                ("red", &mut out.red_offset),
                ("green", &mut out.green_offset),
                ("blue", &mut out.blue_offset),
            ] {
                if let Some(raw) = adj.attr(&XmlNamespace::None, attr_name)
                    && let Some(v) = parse_i64_bytes(raw.trim().as_bytes())
                {
                    *slot = v.clamp(
                        i64::from(ImageEffectsSpec::MIN_OFFSET),
                        i64::from(ImageEffectsSpec::MAX_OFFSET),
                    ) as i16;
                }
            }
        }
    }
}

/// Reads DrawingML pixel/color effects from `<a:blip>` inside `drawing` (defaulting to identity).
#[must_use]
pub fn read_drawing_effects(drawing: &OoxmlElement) -> ImageEffectsSpec {
    let mut out = ImageEffectsSpec::default();
    let Some(blip) = find_first_blip(drawing) else {
        return out;
    };
    let mut has_custom_lum = false;
    for child in &blip.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.namespace != XmlNamespace::DrawingMl {
            continue;
        }
        match ce.local_name.as_ref() {
            "grayscl" => out.color_mode = ImageColorMode::Grayscale,
            "biLevel" => {
                out.color_mode = ImageColorMode::BlackWhite;
                if let Some(raw) = ce.attr(&XmlNamespace::None, "thresh")
                    && let Some(t) = parse_drawingml_pct_1000(raw)
                {
                    out.bilevel_threshold = ((f64::from(t.clamp(0, 100_000)) * 255.0) / 100_000.0)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                }
            }
            "hsl" => {
                if let Some(raw) = ce.attr(&XmlNamespace::None, "sat")
                    && let Some(s) = parse_drawingml_pct_1000(raw)
                {
                    out.saturation = (f64::from(s) / 1000.0).round().clamp(
                        f64::from(ImageEffectsSpec::MIN_OFFSET),
                        f64::from(ImageEffectsSpec::MAX_OFFSET),
                    ) as i16;
                }
            }
            "lum" => {
                if let Some(raw) = ce
                    .attr(&XmlNamespace::None, "bright")
                    .or_else(|| ce.attr(&XmlNamespace::Wml, "bright"))
                    && let Some(b) = parse_drawingml_pct_1000(raw)
                {
                    out.brightness = (f64::from(b) / 1000.0).round().clamp(
                        f64::from(ImageEffectsSpec::MIN_OFFSET),
                        f64::from(ImageEffectsSpec::MAX_OFFSET),
                    ) as i16;
                }
                if let Some(raw) = ce
                    .attr(&XmlNamespace::None, "contrast")
                    .or_else(|| ce.attr(&XmlNamespace::Wml, "contrast"))
                    && let Some(c) = parse_drawingml_pct_1000(raw)
                {
                    out.contrast = (f64::from(c) / 1000.0).round().clamp(
                        f64::from(ImageEffectsSpec::MIN_OFFSET),
                        f64::from(ImageEffectsSpec::MAX_OFFSET),
                    ) as i16;
                }
            }
            "extLst" => read_rocx_image_adjust_ext(ce, &mut out, &mut has_custom_lum),
            _ => {}
        }
    }
    if out.color_mode == ImageColorMode::Normal
        && out.brightness == 70
        && out.contrast == -70
        && !has_custom_lum
    {
        out.color_mode = ImageColorMode::Washout;
    }
    if out.color_mode == ImageColorMode::Washout && !has_custom_lum {
        out.brightness = 0;
        out.contrast = 0;
    }
    out
}

pub(super) fn is_image_adjust_ext(node: &OoxmlNode) -> bool {
    node.as_element().is_some_and(|e| {
        e.namespace == XmlNamespace::DrawingMl
            && e.local_name.as_ref() == "ext"
            && e.attr(&XmlNamespace::None, "uri") == Some(ROCX_IMAGE_ADJUST_EXT_URI)
    })
}

pub(super) fn build_image_adjust_ext(
    effects: &ImageEffectsSpec,
    alloc: &mut NodeIdAllocator,
) -> Option<OoxmlNode> {
    let mut attrs = Vec::new();
    if matches!(
        effects.color_mode,
        ImageColorMode::Washout | ImageColorMode::Sepia | ImageColorMode::Invert
    ) {
        attrs.push(unprefixed_attr("colorMode", effects.color_mode.as_id_str()));
    }
    if (effects.color_mode == ImageColorMode::Washout
        && (effects.brightness != 0 || effects.contrast != 0))
        || (effects.color_mode == ImageColorMode::Normal
            && effects.brightness == 70
            && effects.contrast == -70)
    {
        attrs.push(unprefixed_attr("customLum", "1"));
    }
    if (effects.gamma - ImageEffectsSpec::DEFAULT_GAMMA).abs() >= 1e-6 {
        attrs.push(unprefixed_attr("gamma", effects.gamma.to_string()));
    }
    if effects.red_offset != 0 {
        attrs.push(unprefixed_attr("red", effects.red_offset.to_string()));
    }
    if effects.green_offset != 0 {
        attrs.push(unprefixed_attr("green", effects.green_offset.to_string()));
    }
    if effects.blue_offset != 0 {
        attrs.push(unprefixed_attr("blue", effects.blue_offset.to_string()));
    }
    if attrs.is_empty() {
        return None;
    }
    let adj = Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::Custom,
        namespace: XmlNamespace::from_uri(ROCX_EXT_NS),
        local_name: Arc::from("imageAdjust"),
        meta: ElementMeta::from_parts(
            Some(Arc::from("rocx")),
            Arc::from([NamespaceBinding {
                prefix: "rocx".to_owned(),
                namespace: XmlNamespace::from_uri(ROCX_EXT_NS),
            }]),
        ),
        attributes: attrs.into_boxed_slice(),
        children: Box::new([]),
    });
    Some(OoxmlNode::Element(a_elem(
        alloc,
        NodeKind::Generic,
        "ext",
        vec![unprefixed_attr("uri", ROCX_IMAGE_ADJUST_EXT_URI)],
        vec![OoxmlNode::Element(adj)],
    )))
}

pub(super) fn update_blip_ext_lst_effects(
    mut children: Vec<OoxmlNode>,
    effects: &ImageEffectsSpec,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    let ext_node = if effects.is_identity() {
        None
    } else {
        build_image_adjust_ext(effects, alloc)
    };
    let ext_lst_idx = children.iter().position(|c| {
        c.as_element().is_some_and(|e| {
            e.namespace == XmlNamespace::DrawingMl && e.local_name.as_ref() == "extLst"
        })
    });
    if let Some(idx) = ext_lst_idx
        && let Some(ext_lst) = children[idx].as_element()
    {
        let mut ext_children: Vec<OoxmlNode> = ext_lst
            .children
            .iter()
            .filter(|c| !is_image_adjust_ext(c))
            .cloned()
            .collect();
        if let Some(node) = ext_node {
            ext_children.push(node);
        }
        if ext_children.iter().any(|c| c.as_element().is_some()) {
            children[idx] = OoxmlNode::Element(ext_lst.with_children(ext_children));
        } else {
            children.remove(idx);
        }
        return children;
    }
    if let Some(node) = ext_node {
        children.push(OoxmlNode::Element(a_elem(
            alloc,
            NodeKind::Generic,
            "extLst",
            Vec::new(),
            vec![node],
        )));
    }
    children
}

pub(super) fn build_blip_effect_children(
    effects: &ImageEffectsSpec,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    if effects.is_identity() {
        return Vec::new();
    }
    let mut out = Vec::new();
    match effects.color_mode {
        ImageColorMode::BlackWhite => {
            let thresh =
                ((u32::from(effects.bilevel_threshold) * 100_000 + 127) / 255).min(100_000);
            out.push(OoxmlNode::Element(a_elem(
                alloc,
                NodeKind::Generic,
                "biLevel",
                vec![unprefixed_attr("thresh", thresh.to_string())],
                Vec::new(),
            )));
        }
        ImageColorMode::Grayscale => {
            out.push(OoxmlNode::Element(a_elem(
                alloc,
                NodeKind::Generic,
                "grayscl",
                Vec::new(),
                Vec::new(),
            )));
        }
        _ => {}
    }
    if effects.saturation != 0 {
        let sat = i32::from(effects.saturation) * 1_000;
        out.push(OoxmlNode::Element(a_elem(
            alloc,
            NodeKind::Generic,
            "hsl",
            vec![unprefixed_attr("sat", sat.to_string())],
            Vec::new(),
        )));
    }
    if effects.brightness != 0
        || effects.contrast != 0
        || effects.color_mode == ImageColorMode::Washout
    {
        let (bright_val, contrast_val) = if effects.color_mode == ImageColorMode::Washout
            && effects.brightness == 0
            && effects.contrast == 0
        {
            (70_000, -70_000)
        } else {
            (
                i32::from(effects.brightness) * 1_000,
                i32::from(effects.contrast) * 1_000,
            )
        };
        let mut lum_attrs = Vec::new();
        if bright_val != 0 {
            lum_attrs.push(unprefixed_attr("bright", bright_val.to_string()));
        }
        if contrast_val != 0 {
            lum_attrs.push(unprefixed_attr("contrast", contrast_val.to_string()));
        }
        out.push(OoxmlNode::Element(a_elem(
            alloc,
            NodeKind::Generic,
            "lum",
            lum_attrs,
            Vec::new(),
        )));
    }
    out
}

pub(super) fn update_blip_effects(
    elem: &Arc<OoxmlElement>,
    effects: &ImageEffectsSpec,
    alloc: &mut NodeIdAllocator,
) -> (Arc<OoxmlElement>, bool) {
    if elem.kind == NodeKind::PictureBlip {
        let kept: Vec<OoxmlNode> = elem
            .children
            .iter()
            .filter(|c| {
                c.as_element().is_none_or(|e| {
                    !(e.namespace == XmlNamespace::DrawingMl
                        && matches!(e.local_name.as_ref(), "biLevel" | "grayscl" | "hsl" | "lum"))
                })
            })
            .cloned()
            .collect();
        let mut children = update_blip_ext_lst_effects(kept, effects, alloc);
        let new_effects = build_blip_effect_children(effects, alloc);
        if !new_effects.is_empty() {
            let insert_at = children
                .iter()
                .position(|c| {
                    c.as_element().is_some_and(|e| {
                        e.namespace == XmlNamespace::DrawingMl && e.local_name.as_ref() == "extLst"
                    })
                })
                .unwrap_or(children.len());
            children.splice(insert_at..insert_at, new_effects);
        }
        return (elem.with_children(children), true);
    }

    let mut found_blip = false;
    let mut changed = false;
    let next: Vec<OoxmlNode> = elem
        .children
        .iter()
        .map(|c| {
            if let Some(ce) = c.as_element() {
                let (updated, child_found) = update_blip_effects(ce, effects, alloc);
                if child_found {
                    found_blip = true;
                }
                if !Arc::ptr_eq(&updated, ce) {
                    changed = true;
                }
                OoxmlNode::Element(updated)
            } else {
                c.clone()
            }
        })
        .collect();
    if changed {
        (elem.with_children(next), found_blip)
    } else {
        (Arc::clone(elem), found_blip)
    }
}

pub(super) fn apply_set_drawing_effects(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    drawing_id: NodeId,
    effects: ImageEffectsSpec,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    effects
        .validate()
        .map_err(|e| StoreRejection::InvalidArgs(e.to_string()))?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let drawing = require_editable_drawing(&part, index, drawing_id)?;
    let (updated_drawing, found_blip) = update_blip_effects(&drawing, &effects, alloc);
    if !found_blip {
        return Err(StoreRejection::InvalidOperation(
            "drawing does not contain a picture blip".to_owned(),
        ));
    }
    let updated_part = replace_element_in_part(&part, index, drawing_id, updated_drawing)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![drawing_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}
