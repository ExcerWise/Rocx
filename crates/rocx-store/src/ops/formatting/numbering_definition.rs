use super::{
    AppliedOpSummary, Arc, BULLET_SPECS, BorderAttrsInput, BorderEdgeName, BorderEdgeWrite,
    CONTENT_TYPE_NUMBERING, ElementMeta, HashSet, ImpactClass, LEVEL_COUNT, LEVEL_INDENT_ATTRS,
    ListKind, MAX_TWIPS_SIGNED, NamespaceBinding, NodeId, NodeIdAllocator, NodeKind,
    ORDERED_FORMATS, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, PartId,
    PartIndex, PrefixTag, REL_TYPE_NUMBERING, StoreRejection, TabStopWrite, TargetMode, WmlBuilder,
    XmlNamespace, add_relationship, clone_subtree_fresh_ids, commit_part_to_package, ensure_part,
    find_ppr, push_unique_part, replace_element_in_part, require_paragraph_for_ppr,
    update_paragraph_with_ppr_children, validate_non_empty_xml, validate_tab_stops,
};

pub(crate) fn build_tabs_container(
    stops: &[TabStopWrite],
    in_force_positions: &[i32],
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Option<Arc<OoxmlElement>> {
    let mut tab_children = Vec::with_capacity(stops.len() + in_force_positions.len());
    let mut authored_positions = HashSet::with_capacity(stops.len());

    for &pos in in_force_positions {
        if !stops.iter().any(|s| s.position_twips == pos) && authored_positions.insert(pos) {
            tab_children.push(OoxmlNode::Element(builder.generic_wml(
                alloc.alloc(),
                "tab",
                vec![
                    builder.attr("val", "clear"),
                    builder.attr("pos", pos.to_string()),
                ],
                Vec::new(),
            )));
        }
    }
    for stop in stops {
        let mut attrs = vec![builder.attr("val", stop.alignment.as_wml_str())];
        if stop.leader != crate::ops::TabLeader::None {
            attrs.push(builder.attr("leader", stop.leader.as_wml_str()));
        }
        attrs.push(builder.attr("pos", stop.position_twips.to_string()));
        tab_children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "tab",
            attrs,
            Vec::new(),
        )));
    }
    (!tab_children.is_empty())
        .then(|| builder.generic_wml(alloc.alloc(), "tabs", Vec::new(), tab_children))
}

pub(super) fn apply_set_paragraph_tab_stops(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    paragraph_id: NodeId,
    stops: &[TabStopWrite],
    in_force_positions: &[i32],
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_tab_stops(stops)?;
    for &pos in in_force_positions {
        if !(-MAX_TWIPS_SIGNED..=MAX_TWIPS_SIGNED).contains(&pos) {
            return Err(StoreRejection::InvalidArgs(format!(
                "in-force tab position {pos} out of bounds"
            )));
        }
    }

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_for_ppr(&part, index, paragraph_id)?;
    let builder = WmlBuilder::for_part(&part);

    let ppr_children = find_ppr(para).map_or(&[][..], |(_, p)| &p.children);
    let mut next_ppr_children: Vec<OoxmlNode> = ppr_children
        .iter()
        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("tabs")))
        .cloned()
        .collect();
    if let Some(tabs_elem) = build_tabs_container(stops, in_force_positions, &builder, alloc) {
        next_ppr_children.push(OoxmlNode::Element(tabs_elem));
    }

    let updated_para = update_paragraph_with_ppr_children(para, next_ppr_children, &builder, alloc);
    let updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![paragraph_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(crate) fn validate_border_attrs(input: &BorderAttrsInput<'_>) -> Result<(), StoreRejection> {
    validate_non_empty_xml("border val", input.val)?;
    if input.size_eighths_pt.is_some_and(|sz| sz > 255) {
        return Err(StoreRejection::InvalidArgs(
            "border size_eighths_pt cannot exceed 255".to_owned(),
        ));
    }
    if input.space_pt.is_some_and(|sp| sp > 31) {
        return Err(StoreRejection::InvalidArgs(
            "border space_pt cannot exceed 31".to_owned(),
        ));
    }
    for opt in [
        input.color,
        input.theme_color,
        input.theme_tint,
        input.theme_shade,
    ]
    .into_iter()
    .flatten()
    {
        validate_non_empty_xml("border attribute", opt)?;
    }
    Ok(())
}

pub(crate) fn build_border_elem(
    input: &BorderAttrsInput<'_>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut attrs = vec![builder.attr("val", input.val)];
    if let Some(sz) = input.size_eighths_pt {
        attrs.push(builder.attr("sz", sz.to_string()));
    }
    if let Some(space) = input.space_pt {
        attrs.push(builder.attr("space", space.to_string()));
    }
    if let Some(color) = input.color {
        attrs.push(builder.attr("color", color));
    }
    if let Some(tc) = input.theme_color {
        attrs.push(builder.attr("themeColor", tc));
    }
    if let Some(tt) = input.theme_tint {
        attrs.push(builder.attr("themeTint", tt));
    }
    if let Some(ts) = input.theme_shade {
        attrs.push(builder.attr("themeShade", ts));
    }
    if let Some(shadow) = input.shadow {
        attrs.push(builder.attr("shadow", if shadow { "1" } else { "0" }));
    }
    if let Some(frame) = input.frame {
        attrs.push(builder.attr("frame", if frame { "1" } else { "0" }));
    }
    builder.generic_wml(alloc.alloc(), input.local_name, attrs, Vec::new())
}

pub(crate) fn border_write_as_input(edge: &BorderEdgeWrite) -> BorderAttrsInput<'_> {
    BorderAttrsInput {
        local_name: edge.edge.as_wml_local(),
        val: edge.val.as_str(),
        size_eighths_pt: edge.size_eighths_pt,
        space_pt: edge.space_pt,
        color: edge.color.as_deref(),
        theme_color: edge.theme_color.as_deref(),
        theme_tint: edge.theme_tint.as_deref(),
        theme_shade: edge.theme_shade.as_deref(),
        shadow: edge.shadow,
        frame: edge.frame,
    }
}

pub(super) fn validate_border_edge(edge: &BorderEdgeWrite) -> Result<(), StoreRejection> {
    validate_border_attrs(&border_write_as_input(edge))
}

pub(super) fn build_border_edge_elem(
    edge: &BorderEdgeWrite,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    build_border_elem(&border_write_as_input(edge), builder, alloc)
}

pub(crate) fn validate_paragraph_borders(edges: &[BorderEdgeWrite]) -> Result<(), StoreRejection> {
    let mut seen = HashSet::with_capacity(edges.len());
    for edge in edges {
        if !seen.insert(edge.edge) {
            return Err(StoreRejection::InvalidArgs(format!(
                "duplicate border edge {:?}",
                edge.edge
            )));
        }
        validate_border_edge(edge)?;
    }
    Ok(())
}

pub(crate) fn build_paragraph_borders_container(
    edges: &[BorderEdgeWrite],
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut border_children = Vec::with_capacity(edges.len());
    for edge_name in BorderEdgeName::ALL {
        if let Some(spec) = edges.iter().find(|e| e.edge == edge_name) {
            border_children.push(OoxmlNode::Element(build_border_edge_elem(
                spec, builder, alloc,
            )));
        }
    }
    builder.generic_wml(alloc.alloc(), "pBdr", Vec::new(), border_children)
}

pub(super) fn apply_set_paragraph_borders(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    paragraph_id: NodeId,
    edges: &[BorderEdgeWrite],
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_paragraph_borders(edges)?;

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_for_ppr(&part, index, paragraph_id)?;
    let builder = WmlBuilder::for_part(&part);

    let ppr_children = find_ppr(para).map_or(&[][..], |(_, p)| &p.children);
    let mut next_ppr_children: Vec<OoxmlNode> = ppr_children
        .iter()
        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("pBdr")))
        .cloned()
        .collect();

    if !edges.is_empty() {
        let pbdr = build_paragraph_borders_container(edges, &builder, alloc);
        next_ppr_children.push(OoxmlNode::Element(pbdr));
    }

    let updated_para = update_paragraph_with_ppr_children(para, next_ppr_children, &builder, alloc);
    let updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![paragraph_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(crate) fn build_num_pr(
    ilvl: u8,
    num_id: &str,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let ilvl_elem = builder.generic_wml(
        alloc.alloc(),
        "ilvl",
        vec![builder.attr("val", ilvl.to_string())],
        Vec::new(),
    );
    let num_id_elem = builder.generic_wml(
        alloc.alloc(),
        "numId",
        vec![builder.attr("val", num_id)],
        Vec::new(),
    );
    builder.generic_wml(
        alloc.alloc(),
        "numPr",
        Vec::new(),
        vec![
            OoxmlNode::Element(ilvl_elem),
            OoxmlNode::Element(num_id_elem),
        ],
    )
}

pub(super) fn strip_level_indent_attrs(
    ind: &OoxmlElement,
    alloc: &mut NodeIdAllocator,
) -> Option<Arc<OoxmlElement>> {
    let kept: Vec<OoxmlAttribute> = ind
        .attributes
        .iter()
        .filter(|a| {
            !(a.namespace == XmlNamespace::Wml
                && LEVEL_INDENT_ATTRS.contains(&a.local_name.as_ref()))
        })
        .cloned()
        .collect();
    if kept.is_empty() && ind.children.is_empty() {
        return None;
    }
    Some(Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: ind.kind,
        prefix_tag: ind.prefix_tag,
        namespace: ind.namespace.clone(),
        local_name: Arc::clone(&ind.local_name),
        meta: ind.meta.clone(),
        attributes: kept.into_boxed_slice(),
        children: ind.children.clone(),
    }))
}

pub(super) fn apply_set_list_level(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    paragraph_id: NodeId,
    level: u8,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if level >= LEVEL_COUNT {
        return Err(StoreRejection::InvalidArgs(format!(
            "list level {level} must be 0..=8"
        )));
    }
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_for_ppr(&part, index, paragraph_id)?;
    let ppr_children = find_ppr(para).map_or(&[][..], |(_, p)| &p.children);
    let existing_num_pr = ppr_children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("numPr"))
        .ok_or_else(|| {
            StoreRejection::InvalidOperation("paragraph does not carry w:numPr".to_owned())
        })?;
    let existing_num_id = existing_num_pr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("numId"))
        .and_then(|e| e.wml_attr("val"))
        .ok_or_else(|| StoreRejection::InvalidOperation("w:numPr is missing w:numId".to_owned()))?;
    let prev_ilvl = existing_num_pr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("ilvl"))
        .and_then(|e| e.wml_attr("val"));
    let level_changed = prev_ilvl != Some(level.to_string().as_str());

    let builder = WmlBuilder::for_part(&part);
    let mut num_pr_children = vec![
        OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "ilvl",
            vec![builder.attr("val", level.to_string())],
            Vec::new(),
        )),
        OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "numId",
            vec![builder.attr("val", existing_num_id)],
            Vec::new(),
        )),
    ];
    for child in &existing_num_pr.children {
        if let Some(ce) = child.as_element()
            && !ce.is_wml("ilvl")
            && !ce.is_wml("numId")
        {
            num_pr_children.push(OoxmlNode::Element(clone_subtree_fresh_ids(ce, alloc)));
        }
    }
    let next_num_pr = builder.generic_wml(alloc.alloc(), "numPr", Vec::new(), num_pr_children);

    let mut next_ppr_children = Vec::with_capacity(ppr_children.len());
    for child in ppr_children {
        let Some(ce) = child.as_element() else {
            next_ppr_children.push(child.clone());
            continue;
        };
        if ce.is_wml("numPr") {
            next_ppr_children.push(OoxmlNode::Element(Arc::clone(&next_num_pr)));
        } else if level_changed && ce.is_wml("ind") {
            if let Some(stripped) = strip_level_indent_attrs(ce, alloc) {
                next_ppr_children.push(OoxmlNode::Element(stripped));
            }
        } else {
            next_ppr_children.push(child.clone());
        }
    }

    let updated_para = update_paragraph_with_ppr_children(para, next_ppr_children, &builder, alloc);
    let updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![paragraph_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn empty_numbering_part() -> OoxmlPart {
    let mut alloc = NodeIdAllocator::new();
    let root = Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::W,
        namespace: XmlNamespace::Wml,
        local_name: Arc::from("numbering"),
        meta: ElementMeta::from_parts(
            None,
            Arc::from(vec![NamespaceBinding {
                prefix: "w".to_owned(),
                namespace: XmlNamespace::Wml,
            }]),
        ),
        attributes: Box::new([]),
        children: Box::new([]),
    });
    OoxmlPart {
        part_id: PartId::new("word/numbering.xml").expect("valid numbering part id"),
        content_type: CONTENT_TYPE_NUMBERING.to_owned(),
        root,
    }
}

pub(super) fn build_numbering_level(
    lvl: u8,
    kind: ListKind,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let left_twips = 720 * (i32::from(lvl) + 1);
    let mut children = Vec::with_capacity(6);

    children.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "start",
        vec![builder.attr("val", "1")],
        Vec::new(),
    )));

    let (num_fmt, lvl_text, bullet_font) = match kind {
        ListKind::Bullet => {
            let (glyph, font) = BULLET_SPECS[usize::from(lvl) % BULLET_SPECS.len()];
            ("bullet", glyph.to_owned(), Some(font))
        }
        ListKind::Ordered => {
            let fmt = ORDERED_FORMATS[usize::from(lvl) % ORDERED_FORMATS.len()];
            (fmt, format!("%{}.", lvl + 1), None)
        }
    };

    children.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "numFmt",
        vec![builder.attr("val", num_fmt)],
        Vec::new(),
    )));
    children.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "lvlText",
        vec![builder.attr("val", lvl_text)],
        Vec::new(),
    )));
    children.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "lvlJc",
        vec![builder.attr("val", "left")],
        Vec::new(),
    )));

    let ind = builder.generic_wml(
        alloc.alloc(),
        "ind",
        vec![
            builder.attr("left", left_twips.to_string()),
            builder.attr("hanging", "360"),
        ],
        Vec::new(),
    );
    children.push(OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::ParagraphProperties,
        "pPr",
        Vec::new(),
        vec![OoxmlNode::Element(ind)],
    )));

    if let Some(font) = bullet_font {
        let rfonts = builder.generic_wml(
            alloc.alloc(),
            "rFonts",
            vec![
                builder.attr("ascii", font),
                builder.attr("hAnsi", font),
                builder.attr("hint", "default"),
            ],
            Vec::new(),
        );
        children.push(OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            NodeKind::RunProperties,
            "rPr",
            Vec::new(),
            vec![OoxmlNode::Element(rfonts)],
        )));
    }

    builder.generic_wml(
        alloc.alloc(),
        "lvl",
        vec![builder.attr("ilvl", lvl.to_string())],
        children,
    )
}

pub(crate) fn ensure_numbering_definition(
    pkg: &mut OoxmlPackage,
    num_id: &str,
    list_kind: ListKind,
) -> Result<Option<PartId>, StoreRejection> {
    let numbering_part_id = PartId::new("word/numbering.xml").expect("valid numbering part id");
    let main_id = pkg.main_part_id().clone();
    let has_rel = pkg
        .relationships()
        .find_by_type(Some(&main_id), REL_TYPE_NUMBERING)
        .is_some();

    let (part, existed_part) = match pkg.part(&numbering_part_id) {
        Some(existing) => (existing.clone(), true),
        None => (empty_numbering_part(), false),
    };

    let has_num_def = part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|e| e.is_wml("num") && e.wml_attr("numId") == Some(num_id));

    if existed_part && has_rel && has_num_def {
        return Ok(None);
    }

    let mut next_part = part;
    if !has_num_def {
        let mut alloc = NodeIdAllocator::from_part(&next_part);
        let builder = WmlBuilder::for_part(&next_part);

        let used_abs: HashSet<u32> = next_part
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.is_wml("abstractNum"))
            .filter_map(|e| e.wml_attr("abstractNumId"))
            .filter_map(|v| v.parse::<u32>().ok())
            .collect();
        let abs_id = (0u32..).find(|id| !used_abs.contains(id)).unwrap_or(0);

        let mut abs_children = Vec::with_capacity(usize::from(LEVEL_COUNT) + 1);
        abs_children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "multiLevelType",
            vec![builder.attr("val", "hybridMultilevel")],
            Vec::new(),
        )));
        for lvl in 0..LEVEL_COUNT {
            abs_children.push(OoxmlNode::Element(build_numbering_level(
                lvl, list_kind, &builder, &mut alloc,
            )));
        }
        let abstract_num = builder.generic_wml(
            alloc.alloc(),
            "abstractNum",
            vec![builder.attr("abstractNumId", abs_id.to_string())],
            abs_children,
        );
        let num_elem = builder.generic_wml(
            alloc.alloc(),
            "num",
            vec![builder.attr("numId", num_id)],
            vec![OoxmlNode::Element(builder.generic_wml(
                alloc.alloc(),
                "abstractNumId",
                vec![builder.attr("val", abs_id.to_string())],
                Vec::new(),
            ))],
        );

        let mut next_children = Vec::with_capacity(next_part.root.children.len() + 2);
        let mut inserted_abs = false;
        for child in &next_part.root.children {
            let is_num = child.as_element().is_some_and(|e| e.is_wml("num"));
            if is_num && !inserted_abs {
                next_children.push(OoxmlNode::Element(Arc::clone(&abstract_num)));
                inserted_abs = true;
            }
            next_children.push(child.clone());
        }
        if !inserted_abs {
            next_children.push(OoxmlNode::Element(abstract_num));
        }
        next_children.push(OoxmlNode::Element(num_elem));
        next_part.root = next_part.root.with_children(next_children);
    }

    ensure_part(pkg, next_part).map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
    if !has_rel {
        add_relationship(
            pkg,
            Some(&main_id),
            REL_TYPE_NUMBERING,
            "numbering.xml",
            TargetMode::Internal,
        )
        .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
    }
    Ok(Some(numbering_part_id))
}

pub(super) fn find_matching_num_id(pkg: &OoxmlPackage, kind: ListKind) -> Option<String> {
    let part_id = PartId::new("word/numbering.xml").ok()?;
    let part = pkg.part(&part_id)?;
    let mut abs_matches = HashSet::new();
    for child in &part.root.children {
        let Some(abs) = child.as_element().filter(|e| e.is_wml("abstractNum")) else {
            continue;
        };
        let Some(abs_id) = abs.wml_attr("abstractNumId") else {
            continue;
        };
        let is_bullet = abs
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("lvl"))
            .and_then(|lvl| {
                lvl.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|e| e.is_wml("numFmt"))
            })
            .and_then(|nf| nf.wml_attr("val"))
            == Some("bullet");
        if (kind == ListKind::Bullet) == is_bullet {
            abs_matches.insert(abs_id.to_owned());
        }
    }
    for child in &part.root.children {
        let Some(num) = child.as_element().filter(|e| e.is_wml("num")) else {
            continue;
        };
        let Some(num_id) = num.wml_attr("numId") else {
            continue;
        };
        let abs_id = num
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("abstractNumId"))
            .and_then(|e| e.wml_attr("val"));
        if abs_id.is_some_and(|aid| abs_matches.contains(aid)) {
            return Some(num_id.to_owned());
        }
    }
    None
}

pub(crate) fn ensure_comment_list_num_id(
    pkg: &mut OoxmlPackage,
    kind: ListKind,
    requested: Option<&str>,
    touched: &mut Vec<PartId>,
) -> Result<String, StoreRejection> {
    let target_id = if let Some(req) = requested.filter(|s| !s.trim().is_empty()) {
        validate_non_empty_xml("num_id", req)?;
        if req.parse::<u32>().is_err() || req == "0" {
            return Err(StoreRejection::InvalidArgs(format!(
                "comment list num_id `{req}` must be a positive integer"
            )));
        }
        req.to_owned()
    } else if let Some(existing) = find_matching_num_id(pkg, kind) {
        existing
    } else {
        let used: HashSet<u32> = PartId::new("word/numbering.xml")
            .ok()
            .and_then(|pid| pkg.part(&pid))
            .map(|part| {
                part.root
                    .children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .filter(|e| e.is_wml("num"))
                    .filter_map(|e| e.wml_attr("numId"))
                    .filter_map(|v| v.parse::<u32>().ok())
                    .collect()
            })
            .unwrap_or_default();
        (1u32..)
            .find(|id| !used.contains(id))
            .unwrap_or(1)
            .to_string()
    };

    let main_id = pkg.main_part_id().clone();
    let had_rel = pkg
        .relationships()
        .find_by_type(Some(&main_id), REL_TYPE_NUMBERING)
        .is_some();
    if let Some(num_part_id) = ensure_numbering_definition(pkg, &target_id, kind)? {
        push_unique_part(touched, num_part_id);
        if !had_rel && let Ok(rels_id) = crate::opc_names::rels_part_for(Some(&main_id)) {
            push_unique_part(touched, rels_id);
        }
    }
    Ok(target_id)
}

pub(super) fn apply_set_list_numbering(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    op_data: (NodeId, Option<&str>, u8, ListKind),
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let (paragraph_id, num_id, level, list_kind) = op_data;
    if level >= LEVEL_COUNT {
        return Err(StoreRejection::InvalidArgs(format!(
            "list level {level} must be 0..=8"
        )));
    }
    if let Some(id) = num_id {
        validate_non_empty_xml("num_id", id)?;
        if id.parse::<u32>().is_err() {
            return Err(StoreRejection::InvalidArgs(format!(
                "num_id `{id}` must be a non-negative integer"
            )));
        }
    }

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_for_ppr(&part, index, paragraph_id)?;
    let builder = WmlBuilder::for_part(&part);

    let ppr_children = find_ppr(para).map_or(&[][..], |(_, p)| &p.children);
    let mut next_ppr_children: Vec<OoxmlNode> = ppr_children
        .iter()
        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("numPr")))
        .cloned()
        .collect();

    let mut touched_parts = vec![target_part.clone()];
    let mut impact = ImpactClass::ParagraphLocal;

    if let Some(id) = num_id {
        if id != "0"
            && let Some(num_part_id) = ensure_numbering_definition(pkg, id, list_kind)?
        {
            touched_parts.push(num_part_id);
            impact = ImpactClass::Global;
        }
        let num_pr = build_num_pr(level, id, &builder, alloc);
        next_ppr_children.push(OoxmlNode::Element(num_pr));
    }

    let updated_para = update_paragraph_with_ppr_children(para, next_ppr_children, &builder, alloc);
    let updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact,
        dirty_nodes: vec![paragraph_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}
