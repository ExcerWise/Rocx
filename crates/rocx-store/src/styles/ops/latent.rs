use super::{
    Arc, LatentStyleException, LatentStylesSpec, MAX_LATENT_STYLE_EXCEPTIONS, NodeIdAllocator,
    OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, PartId, StoreRejection, WmlBuilder,
    ensure_part, ensure_styles_part_for_list_link, map_store_err, read_latent_styles,
    sort_styles_root_children, styles_part_id, validate_non_empty_xml,
};

pub(super) fn build_latent_exception_elem(
    exc: &LatentStyleException,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    validate_non_empty_xml("latent style exception name", &exc.name)?;
    if exc.name.contains(['\r', '\n']) {
        return Err(StoreRejection::InvalidArgs(
            "latent style exception name cannot contain line breaks".to_owned(),
        ));
    }
    let mut attrs = vec![builder.attr("name", exc.name.as_str())];
    if let Some(v) = exc.locked {
        attrs.push(builder.attr("locked", if v { "1" } else { "0" }));
    }
    if let Some(p) = exc.ui_priority {
        attrs.push(builder.attr("uiPriority", p.to_string()));
    }
    if let Some(v) = exc.semi_hidden {
        attrs.push(builder.attr("semiHidden", if v { "1" } else { "0" }));
    }
    if let Some(v) = exc.unhide_when_used {
        attrs.push(builder.attr("unhideWhenUsed", if v { "1" } else { "0" }));
    }
    if let Some(v) = exc.q_format {
        attrs.push(builder.attr("qFormat", if v { "1" } else { "0" }));
    }
    Ok(builder.generic_wml(alloc.alloc(), "lsdException", attrs, Vec::new()))
}

pub(super) fn build_latent_styles_elem(
    spec: &LatentStylesSpec,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    if spec.exceptions.len() > MAX_LATENT_STYLE_EXCEPTIONS {
        return Err(StoreRejection::InvalidArgs(format!(
            "latent style exceptions exceed {MAX_LATENT_STYLE_EXCEPTIONS}"
        )));
    }
    let mut attrs = Vec::new();
    if let Some(v) = spec.def_locked_state {
        attrs.push(builder.attr("defLockedState", if v { "1" } else { "0" }));
    }
    if let Some(p) = spec.def_ui_priority {
        attrs.push(builder.attr("defUIPriority", p.to_string()));
    }
    if let Some(v) = spec.def_semi_hidden {
        attrs.push(builder.attr("defSemiHidden", if v { "1" } else { "0" }));
    }
    if let Some(v) = spec.def_unhide_when_used {
        attrs.push(builder.attr("defUnhideWhenUsed", if v { "1" } else { "0" }));
    }
    if let Some(v) = spec.def_q_format {
        attrs.push(builder.attr("defQFormat", if v { "1" } else { "0" }));
    }
    if let Some(c) = spec.count {
        attrs.push(builder.attr("count", c.to_string()));
    }
    let mut children = Vec::with_capacity(spec.exceptions.len());
    for exc in &spec.exceptions {
        children.push(OoxmlNode::Element(build_latent_exception_elem(
            exc, builder, alloc,
        )?));
    }
    Ok(builder.generic_wml(alloc.alloc(), "latentStyles", attrs, children))
}

pub(super) fn write_latent_styles_tracked(
    pkg: &mut OoxmlPackage,
    spec: &LatentStylesSpec,
) -> Result<Vec<PartId>, StoreRejection> {
    let (styles_id, touched) = ensure_styles_part_for_list_link(pkg)?;
    let part = pkg
        .part(&styles_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let builder = WmlBuilder::for_part(&part);
    let mut alloc = NodeIdAllocator::from_part(&part);
    let ls_elem = build_latent_styles_elem(spec, &builder, &mut alloc)?;
    let mut root_children: Vec<OoxmlNode> = part
        .root
        .children
        .iter()
        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("latentStyles")))
        .cloned()
        .collect();
    root_children.push(OoxmlNode::Element(ls_elem));
    let updated_part = OoxmlPart {
        part_id: part.part_id.clone(),
        content_type: part.content_type.clone(),
        root: part
            .root
            .with_children(sort_styles_root_children(root_children)),
    };
    ensure_part(pkg, updated_part).map_err(map_store_err)?;
    Ok(touched)
}

pub(super) fn upsert_latent_style_exception_tracked(
    pkg: &mut OoxmlPackage,
    exception: LatentStyleException,
) -> Result<Vec<PartId>, StoreRejection> {
    validate_non_empty_xml("latent style exception name", &exception.name)?;
    let mut spec = read_latent_styles(pkg).unwrap_or_default();
    if let Some(existing) = spec
        .exceptions
        .iter_mut()
        .find(|e| e.name == exception.name)
    {
        *existing = exception;
    } else {
        spec.exceptions.push(exception);
    }
    write_latent_styles_tracked(pkg, &spec)
}

/// Replaces `<w:latentStyles>` inside `word/styles.xml`, creating `word/styles.xml` if needed.
pub fn write_latent_styles(
    pkg: &mut OoxmlPackage,
    spec: &LatentStylesSpec,
) -> Result<PartId, StoreRejection> {
    write_latent_styles_tracked(pkg, spec)?;
    styles_part_id(pkg).ok_or(StoreRejection::NodeNotFound)
}

/// Inserts or updates a single `<w:lsdException>` inside `<w:latentStyles>` of `word/styles.xml`.
pub fn upsert_latent_style_exception(
    pkg: &mut OoxmlPackage,
    exception: LatentStyleException,
) -> Result<PartId, StoreRejection> {
    upsert_latent_style_exception_tracked(pkg, exception)?;
    styles_part_id(pkg).ok_or(StoreRejection::NodeNotFound)
}

/// Removes the `<w:lsdException>` matching `name` from `<w:latentStyles>`, returning `true` if removed.
pub fn remove_latent_style_exception(
    pkg: &mut OoxmlPackage,
    name: &str,
) -> Result<bool, StoreRejection> {
    let Some(mut spec) = read_latent_styles(pkg) else {
        return Ok(false);
    };
    let before = spec.exceptions.len();
    spec.exceptions.retain(|e| e.name != name);
    if spec.exceptions.len() == before {
        return Ok(false);
    }
    write_latent_styles_tracked(pkg, &spec)?;
    Ok(true)
}
