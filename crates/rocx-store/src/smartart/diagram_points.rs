use super::{
    AdjMap, BTreeMap, BTreeSet, CONTENT_TYPE_DIAGRAM_DATA, DSP_NS, DspCanvas, DspFillSpec,
    EMU_PER_PT_F64, EmuRect, MAX_SMARTART_NODES, NodeId, NodeIdAllocator, OoxmlElement, OoxmlNode,
    OoxmlPackage, OoxmlPart, ParsedDataPoints, PartId, REL_TYPE_DIAGRAM_DRAWING, ResourceLimits,
    SmartArtColorPalette, SmartArtLayoutKind, SmartArtNode, SmartArtNodeRole, TargetMode,
    WarningCollector, XmlNamespace, a_elem, build_ooxml_part, build_smartart_subtree,
    extract_pt_label, find_dgm_child, find_element_in_part, is_dgm_elem, parse_i64_bytes,
    read_xml_bounded, unprefixed,
};

pub(super) fn record_doc_pr_set_hints(
    pt: &OoxmlElement,
    doc_lo_type: &mut Option<String>,
    doc_lo_cat: &mut Option<String>,
    doc_cs_type: &mut Option<String>,
    doc_cs_cat: &mut Option<String>,
) {
    let Some(pr_set) = find_dgm_child(pt, "prSet") else {
        return;
    };
    if doc_lo_type.is_none() {
        *doc_lo_type = pr_set
            .attr(&XmlNamespace::None, "loTypeId")
            .map(str::to_owned);
    }
    if doc_lo_cat.is_none() {
        *doc_lo_cat = pr_set
            .attr(&XmlNamespace::None, "loCatId")
            .map(str::to_owned);
    }
    if doc_cs_type.is_none() {
        *doc_cs_type = pr_set
            .attr(&XmlNamespace::None, "csTypeId")
            .map(str::to_owned);
    }
    if doc_cs_cat.is_none() {
        *doc_cs_cat = pr_set
            .attr(&XmlNamespace::None, "csCatId")
            .map(str::to_owned);
    }
}

pub(super) fn collect_diagram_points(pt_lst: Option<&OoxmlElement>) -> ParsedDataPoints {
    let mut doc_ids = BTreeSet::new();
    let mut pt_order = Vec::new();
    let mut points = BTreeMap::new();
    let mut doc_lo_type = None;
    let mut doc_lo_cat = None;
    let mut doc_cs_type = None;
    let mut doc_cs_cat = None;

    let Some(list) = pt_lst else {
        return ParsedDataPoints {
            doc_ids,
            pt_order,
            points,
            doc_lo_type,
            doc_lo_cat,
            doc_cs_type,
            doc_cs_cat,
        };
    };

    for child in &list.children {
        let Some(pt) = child.as_element() else {
            continue;
        };
        if !is_dgm_elem(pt, "pt") {
            continue;
        }
        let Some(model_id) = pt.attr(&XmlNamespace::None, "modelId") else {
            continue;
        };
        let pt_type = pt.attr(&XmlNamespace::None, "type").unwrap_or("node");
        if pt_type == "doc" {
            doc_ids.insert(model_id.to_owned());
            record_doc_pr_set_hints(
                pt,
                &mut doc_lo_type,
                &mut doc_lo_cat,
                &mut doc_cs_type,
                &mut doc_cs_cat,
            );
            continue;
        }
        if !matches!(pt_type, "node" | "asst") {
            continue;
        }
        if !points.contains_key(model_id) {
            let role = if pt_type == "asst" {
                SmartArtNodeRole::Assistant
            } else {
                SmartArtNodeRole::Subordinate
            };
            pt_order.push(model_id.to_owned());
            points.insert(model_id.to_owned(), (extract_pt_label(pt), role));
        }
    }

    ParsedDataPoints {
        doc_ids,
        pt_order,
        points,
        doc_lo_type,
        doc_lo_cat,
        doc_cs_type,
        doc_cs_cat,
    }
}

pub(super) fn collect_par_of_edges(
    cxn_lst: Option<&OoxmlElement>,
    points: &BTreeMap<String, (String, SmartArtNodeRole)>,
) -> (AdjMap, BTreeSet<String>) {
    let mut adj: AdjMap = BTreeMap::new();
    let mut has_semantic_parent = BTreeSet::new();

    let Some(list) = cxn_lst else {
        return (adj, has_semantic_parent);
    };

    for (edge_idx, child) in list.children.iter().enumerate() {
        let Some(cxn) = child.as_element() else {
            continue;
        };
        if !is_dgm_elem(cxn, "cxn") {
            continue;
        }
        let cxn_type = cxn.attr(&XmlNamespace::None, "type").unwrap_or("parOf");
        if cxn_type != "parOf" {
            continue;
        }
        let Some(src_id) = cxn.attr(&XmlNamespace::None, "srcId") else {
            continue;
        };
        let Some(dest_id) = cxn.attr(&XmlNamespace::None, "destId") else {
            continue;
        };
        if !points.contains_key(dest_id) {
            continue;
        }
        let src_ord = cxn
            .attr(&XmlNamespace::None, "srcOrd")
            .and_then(|s| parse_i64_bytes(s.as_bytes()))
            .unwrap_or(i64::MAX);
        adj.entry(src_id.to_owned())
            .or_default()
            .push((src_ord, edge_idx, dest_id.to_owned()));
        if points.contains_key(src_id) && src_id != dest_id {
            has_semantic_parent.insert(dest_id.to_owned());
        }
    }

    for edges in adj.values_mut() {
        edges.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    }
    (adj, has_semantic_parent)
}

/// Parses a `<dgm:dataModel>` element into a bounded, cycle-safe [`SmartArtNode`] hierarchy.
#[must_use]
pub fn parse_diagram_data_element(root: &OoxmlElement) -> Vec<SmartArtNode> {
    let parsed = collect_diagram_points(find_dgm_child(root, "ptLst"));
    if parsed.points.is_empty() {
        return Vec::new();
    }
    let (adj, has_semantic_parent) =
        collect_par_of_edges(find_dgm_child(root, "cxnLst"), &parsed.points);

    let mut root_ids = Vec::new();
    let mut seen_roots = BTreeSet::new();
    for doc_id in &parsed.doc_ids {
        if let Some(edges) = adj.get(doc_id) {
            for (_, _, dest_id) in edges {
                if seen_roots.insert(dest_id.clone()) {
                    root_ids.push(dest_id.clone());
                }
            }
        }
    }
    for id in &parsed.pt_order {
        if !has_semantic_parent.contains(id) && seen_roots.insert(id.clone()) {
            root_ids.push(id.clone());
        }
    }
    if root_ids.is_empty() {
        for id in &parsed.pt_order {
            root_ids.push(id.clone());
        }
    }

    let mut visited = BTreeSet::new();
    let mut total_count = 0usize;
    let mut out = Vec::new();
    for root_id in root_ids {
        if total_count >= MAX_SMARTART_NODES {
            break;
        }
        if let Some(node) = build_smartart_subtree(
            &root_id,
            1,
            &mut total_count,
            &parsed.points,
            &adj,
            &mut visited,
        ) {
            out.push(node);
        }
    }
    out
}

/// Parses a modeled `word/diagrams/data*.xml` [`OoxmlPart`] into a cycle-safe node hierarchy.
#[must_use]
pub fn parse_diagram_data_part(part: &OoxmlPart) -> Vec<SmartArtNode> {
    parse_diagram_data_element(&part.root)
}

/// Parses raw `<dgm:dataModel>` XML text into a bounded, cycle-safe [`SmartArtNode`] hierarchy.
#[must_use]
pub fn parse_diagram_data_xml_str(xml: &str) -> Vec<SmartArtNode> {
    let Ok(raw) = read_xml_bounded(xml.as_bytes(), &ResourceLimits::DEFAULT) else {
        return Vec::new();
    };
    let Ok(part_id) = PartId::new("word/diagrams/data1.xml") else {
        return Vec::new();
    };
    let mut warnings = WarningCollector::new(16);
    let Ok(part) = build_ooxml_part(part_id, CONTENT_TYPE_DIAGRAM_DATA, &raw, &mut warnings) else {
        return Vec::new();
    };
    parse_diagram_data_part(&part)
}

pub(super) fn match_layout_token(token: &str) -> Option<SmartArtLayoutKind> {
    let tail = token.rsplit(['/', ':']).next().unwrap_or(token).trim();
    if let Some(exact) = SmartArtLayoutKind::from_id_str(tail) {
        return Some(exact);
    }
    let lower = token.to_ascii_lowercase();
    if lower.contains("venn") || lower.contains("radialvenn") {
        Some(SmartArtLayoutKind::RadialVenn)
    } else if lower.contains("orgchart") || lower.contains("org_chart") {
        Some(SmartArtLayoutKind::OrgChart)
    } else if lower.contains("chevron") {
        Some(SmartArtLayoutKind::ChevronProcess)
    } else if lower.contains("pictureaccent")
        || lower.contains("picture_accent")
        || lower.contains("accentprocess")
    {
        Some(SmartArtLayoutKind::PictureAccentList)
    } else if lower.contains("timeline") {
        Some(SmartArtLayoutKind::VerticalTimeline)
    } else if lower.contains("pyramid") {
        Some(SmartArtLayoutKind::BasicPyramid)
    } else if lower.contains("matrix") {
        Some(SmartArtLayoutKind::BasicMatrix)
    } else if lower.contains("hierarchy") {
        Some(SmartArtLayoutKind::Hierarchy)
    } else if lower.contains("cycle") {
        Some(SmartArtLayoutKind::BasicCycle)
    } else if lower.contains("process") {
        Some(SmartArtLayoutKind::BasicProcess)
    } else if lower.contains("list") || lower.contains("block") {
        Some(SmartArtLayoutKind::BasicBlockList)
    } else if lower.contains("relationship") {
        Some(SmartArtLayoutKind::RadialVenn)
    } else {
        None
    }
}

pub(super) fn match_palette_token(token: &str) -> Option<SmartArtColorPalette> {
    let tail = token.rsplit(['/', ':']).next().unwrap_or(token).trim();
    if let Some(exact) = SmartArtColorPalette::from_id_str(tail) {
        return Some(exact);
    }
    let lower = token.to_ascii_lowercase();
    if lower.contains("highcontrast")
        || lower.contains("high_contrast")
        || lower.contains("contrast")
    {
        Some(SmartArtColorPalette::HighContrast)
    } else if lower.contains("mono") || lower.contains("gray") {
        Some(SmartArtColorPalette::Monochrome)
    } else if lower.contains("colorful") {
        Some(SmartArtColorPalette::Colorful)
    } else if lower.contains("accent2") {
        Some(SmartArtColorPalette::Accent2)
    } else if lower.contains("accent3") {
        Some(SmartArtColorPalette::Accent3)
    } else if lower.contains("accent1") {
        Some(SmartArtColorPalette::Accent1)
    } else {
        None
    }
}

pub(super) fn find_cat_lst_match<T>(
    root: &OoxmlElement,
    matcher: fn(&str) -> Option<T>,
) -> Option<T> {
    let cat_lst = find_dgm_child(root, "catLst")?;
    for child in &cat_lst.children {
        let Some(cat) = child.as_element() else {
            continue;
        };
        if is_dgm_elem(cat, "cat")
            && let Some(ty) = cat.attr(&XmlNamespace::None, "type")
            && let Some(matched) = matcher(ty)
        {
            return Some(matched);
        }
    }
    None
}

pub(super) fn resolve_layout_from_parts(
    data_part: &OoxmlPart,
    layout_part: Option<&OoxmlPart>,
) -> SmartArtLayoutKind {
    let pts = collect_diagram_points(find_dgm_child(&data_part.root, "ptLst"));
    if let Some(kind) = pts.doc_lo_type.as_deref().and_then(match_layout_token) {
        return kind;
    }
    if let Some(kind) = pts.doc_lo_cat.as_deref().and_then(match_layout_token) {
        return kind;
    }
    if let Some(lp) = layout_part {
        if let Some(uid) = lp.root.attr(&XmlNamespace::None, "uniqueId")
            && let Some(kind) = match_layout_token(uid)
        {
            return kind;
        }
        if let Some(title) = find_dgm_child(&lp.root, "title")
            && let Some(val) = title.attr(&XmlNamespace::None, "val")
            && let Some(kind) = match_layout_token(val)
        {
            return kind;
        }
        if let Some(kind) = find_cat_lst_match(&lp.root, match_layout_token) {
            return kind;
        }
    }
    SmartArtLayoutKind::BasicBlockList
}

pub(super) fn resolve_palette_from_parts(
    data_part: &OoxmlPart,
    colors_part: Option<&OoxmlPart>,
) -> SmartArtColorPalette {
    let pts = collect_diagram_points(find_dgm_child(&data_part.root, "ptLst"));
    if let Some(pal) = pts.doc_cs_type.as_deref().and_then(match_palette_token) {
        return pal;
    }
    if let Some(pal) = pts.doc_cs_cat.as_deref().and_then(match_palette_token) {
        return pal;
    }
    if let Some(cp) = colors_part {
        if let Some(uid) = cp.root.attr(&XmlNamespace::None, "uniqueId")
            && let Some(pal) = match_palette_token(uid)
        {
            return pal;
        }
        if let Some(title) = find_dgm_child(&cp.root, "title")
            && let Some(val) = title.attr(&XmlNamespace::None, "val")
            && let Some(pal) = match_palette_token(val)
        {
            return pal;
        }
        if let Some(pal) = find_cat_lst_match(&cp.root, match_palette_token) {
            return pal;
        }
    }
    SmartArtColorPalette::Accent1
}

/// Locates `<dgm:relIds>` anywhere within `elem`.
#[must_use]
pub(crate) fn find_dgm_rel_ids(elem: &OoxmlElement) -> Option<&OoxmlElement> {
    let mut stack = vec![elem];
    while let Some(cur) = stack.pop() {
        if is_dgm_elem(cur, "relIds") {
            return Some(cur);
        }
        for child in cur.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push(ce);
            }
        }
    }
    None
}

pub(super) fn resolve_rel_part<'a>(
    pkg: &'a OoxmlPackage,
    owner_part: &PartId,
    rel_ids: &OoxmlElement,
    attr_local: &str,
) -> Option<&'a OoxmlPart> {
    let rid = rel_ids.attr(&XmlNamespace::Rels, attr_local)?;
    let rel = pkg.relationships().find_by_id(Some(owner_part), rid)?;
    if rel.target_mode != TargetMode::Internal {
        return None;
    }
    let target = rel.resolved_target.as_ref()?;
    pkg.part(target)
}

pub(super) fn find_data_model_ext_el(root: &OoxmlElement) -> Option<&OoxmlElement> {
    let mut stack = vec![root];
    while let Some(cur) = stack.pop() {
        if cur.namespace.as_str() == DSP_NS && cur.local_name.as_ref() == "dataModelExt" {
            return Some(cur);
        }
        for child in cur.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push(ce);
            }
        }
    }
    None
}

pub(crate) fn data_model_ext_rel_id(data_part: &OoxmlPart) -> Option<&str> {
    let ext = find_data_model_ext_el(&data_part.root)?;
    ext.attr(&XmlNamespace::None, "relId")
        .or_else(|| ext.attr(&XmlNamespace::Rels, "id"))
        .or_else(|| ext.attr(&XmlNamespace::Rels, "relId"))
}

/// Returns `true` when `data_part` carries an invalidated `<dsp:dataModelExt relId=""/>` marker.
#[must_use]
pub fn is_diagram_drawing_invalidated(data_part: &OoxmlPart) -> bool {
    find_data_model_ext_el(&data_part.root).is_some_and(|ext| {
        let rid = ext
            .attr(&XmlNamespace::None, "relId")
            .or_else(|| ext.attr(&XmlNamespace::Rels, "id"))
            .or_else(|| ext.attr(&XmlNamespace::Rels, "relId"));
        rid.is_some_and(|v| v.trim().is_empty())
    })
}

pub(super) fn part_numeric_suffix(part_id: &PartId) -> Option<u32> {
    let stem = part_id.as_str().rsplit('/').next()?.strip_suffix(".xml")?;
    let digits: String = stem.chars().skip_while(|c| !c.is_ascii_digit()).collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse::<u32>().ok()
    }
}

/// Resolves the SmartArt `word/diagrams/data*.xml` part for `drawing_id` in `part_id`.
#[must_use]
pub fn find_diagram_data_part<'a>(
    pkg: &'a OoxmlPackage,
    part_id: &PartId,
    drawing_id: NodeId,
) -> Option<&'a OoxmlPart> {
    let part = pkg.part(part_id)?;
    let drawing = find_element_in_part(part, drawing_id)?;
    let rel_ids = find_dgm_rel_ids(drawing)?;
    resolve_rel_part(pkg, part_id, rel_ids, "dm")
}

/// Resolves the sibling `word/diagrams/drawing*.xml` part for a SmartArt drawing, if present and non-invalidated.
#[must_use]
pub fn find_diagram_drawing_part<'a>(
    pkg: &'a OoxmlPackage,
    part_id: &PartId,
    drawing_id: NodeId,
) -> Option<&'a OoxmlPart> {
    let data_part = find_diagram_data_part(pkg, part_id, drawing_id)?;
    if is_diagram_drawing_invalidated(data_part) {
        return None;
    }
    if let Some(rel_id) = data_model_ext_rel_id(data_part).filter(|r| !r.trim().is_empty()) {
        let rel = pkg
            .relationships()
            .find_by_id(Some(&data_part.part_id), rel_id)?;
        if rel.target_mode == TargetMode::Internal
            && let Some(target) = rel.resolved_target.as_ref()
            && let Some(found) = pkg.part(target)
        {
            return Some(found);
        }
    }
    for rel in pkg.relationships().for_owner(Some(&data_part.part_id)) {
        if rel.rel_type == REL_TYPE_DIAGRAM_DRAWING
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = rel.resolved_target.as_ref()
            && let Some(found) = pkg.part(target)
        {
            return Some(found);
        }
    }
    let data_idx = part_numeric_suffix(&data_part.part_id);
    let mut owner_candidates: Vec<&PartId> = pkg
        .relationships()
        .for_owner(Some(part_id))
        .iter()
        .filter(|rel| {
            rel.rel_type == REL_TYPE_DIAGRAM_DRAWING && rel.target_mode == TargetMode::Internal
        })
        .filter_map(|rel| rel.resolved_target.as_ref())
        .collect();
    if let Some(idx) = data_idx
        && let Some(matched) = owner_candidates
            .iter()
            .copied()
            .find(|p| part_numeric_suffix(p) == Some(idx))
    {
        return pkg.part(matched);
    }
    if owner_candidates.len() == 1 {
        return pkg.part(owner_candidates.remove(0));
    }
    None
}

pub(super) const fn palette_fill_spec(palette: SmartArtColorPalette, index: usize) -> DspFillSpec {
    let slot = index % 6;
    match palette {
        SmartArtColorPalette::Accent1 => match slot {
            0 => DspFillSpec {
                scheme: Some("accent1"),
                tint_100k: None,
                shade_100k: None,
                srgb: "4472C4",
                dark_text: false,
            },
            1 => DspFillSpec {
                scheme: Some("accent1"),
                tint_100k: Some("CCCCCC"),
                shade_100k: None,
                srgb: "698ED0",
                dark_text: true,
            },
            2 => DspFillSpec {
                scheme: Some("accent1"),
                tint_100k: None,
                shade_100k: Some("D9000"),
                srgb: "3A61A7",
                dark_text: false,
            },
            3 => DspFillSpec {
                scheme: Some("accent1"),
                tint_100k: Some("99999"),
                shade_100k: None,
                srgb: "8FAADC",
                dark_text: true,
            },
            4 => DspFillSpec {
                scheme: Some("accent1"),
                tint_100k: None,
                shade_100k: Some("B3000"),
                srgb: "305089",
                dark_text: false,
            },
            _ => DspFillSpec {
                scheme: Some("accent1"),
                tint_100k: Some("66666"),
                shade_100k: None,
                srgb: "B4C7E7",
                dark_text: true,
            },
        },
        SmartArtColorPalette::Colorful => match slot {
            0 => DspFillSpec {
                scheme: Some("accent1"),
                tint_100k: None,
                shade_100k: None,
                srgb: "4472C4",
                dark_text: false,
            },
            1 => DspFillSpec {
                scheme: Some("accent2"),
                tint_100k: None,
                shade_100k: None,
                srgb: "ED7D31",
                dark_text: false,
            },
            2 => DspFillSpec {
                scheme: Some("accent3"),
                tint_100k: None,
                shade_100k: None,
                srgb: "70AD47",
                dark_text: false,
            },
            3 => DspFillSpec {
                scheme: Some("accent4"),
                tint_100k: None,
                shade_100k: None,
                srgb: "FFC000",
                dark_text: true,
            },
            4 => DspFillSpec {
                scheme: Some("accent5"),
                tint_100k: None,
                shade_100k: None,
                srgb: "5B9BD5",
                dark_text: false,
            },
            _ => DspFillSpec {
                scheme: Some("accent6"),
                tint_100k: None,
                shade_100k: None,
                srgb: "A5A5A5",
                dark_text: true,
            },
        },
        SmartArtColorPalette::Accent2 => match slot {
            0 => DspFillSpec {
                scheme: Some("accent2"),
                tint_100k: None,
                shade_100k: None,
                srgb: "ED7D31",
                dark_text: false,
            },
            1 => DspFillSpec {
                scheme: Some("accent2"),
                tint_100k: Some("CCCCCC"),
                shade_100k: None,
                srgb: "F1975A",
                dark_text: true,
            },
            2 => DspFillSpec {
                scheme: Some("accent2"),
                tint_100k: None,
                shade_100k: Some("D9000"),
                srgb: "C96A2A",
                dark_text: false,
            },
            3 => DspFillSpec {
                scheme: Some("accent2"),
                tint_100k: Some("99999"),
                shade_100k: None,
                srgb: "F4B183",
                dark_text: true,
            },
            4 => DspFillSpec {
                scheme: Some("accent2"),
                tint_100k: None,
                shade_100k: Some("B3000"),
                srgb: "A65722",
                dark_text: false,
            },
            _ => DspFillSpec {
                scheme: Some("accent2"),
                tint_100k: Some("66666"),
                shade_100k: None,
                srgb: "F8CBAD",
                dark_text: true,
            },
        },
        SmartArtColorPalette::Accent3 => match slot {
            0 => DspFillSpec {
                scheme: Some("accent3"),
                tint_100k: None,
                shade_100k: None,
                srgb: "70AD47",
                dark_text: false,
            },
            1 => DspFillSpec {
                scheme: Some("accent3"),
                tint_100k: Some("CCCCCC"),
                shade_100k: None,
                srgb: "8DBD6C",
                dark_text: true,
            },
            2 => DspFillSpec {
                scheme: Some("accent3"),
                tint_100k: None,
                shade_100k: Some("D9000"),
                srgb: "5F933C",
                dark_text: false,
            },
            3 => DspFillSpec {
                scheme: Some("accent3"),
                tint_100k: Some("99999"),
                shade_100k: None,
                srgb: "A9D18E",
                dark_text: true,
            },
            4 => DspFillSpec {
                scheme: Some("accent3"),
                tint_100k: None,
                shade_100k: Some("B3000"),
                srgb: "4E7932",
                dark_text: false,
            },
            _ => DspFillSpec {
                scheme: Some("accent3"),
                tint_100k: Some("66666"),
                shade_100k: None,
                srgb: "C5E0B4",
                dark_text: true,
            },
        },
        SmartArtColorPalette::Monochrome => match slot {
            0 => DspFillSpec {
                scheme: None,
                tint_100k: None,
                shade_100k: None,
                srgb: "374151",
                dark_text: false,
            },
            1 => DspFillSpec {
                scheme: None,
                tint_100k: None,
                shade_100k: None,
                srgb: "4B5563",
                dark_text: false,
            },
            2 => DspFillSpec {
                scheme: None,
                tint_100k: None,
                shade_100k: None,
                srgb: "6B7280",
                dark_text: false,
            },
            3 => DspFillSpec {
                scheme: None,
                tint_100k: None,
                shade_100k: None,
                srgb: "9CA3AF",
                dark_text: true,
            },
            4 => DspFillSpec {
                scheme: None,
                tint_100k: None,
                shade_100k: None,
                srgb: "D1D5DB",
                dark_text: true,
            },
            _ => DspFillSpec {
                scheme: None,
                tint_100k: None,
                shade_100k: None,
                srgb: "E5E7EB",
                dark_text: true,
            },
        },
        SmartArtColorPalette::HighContrast => match slot {
            0 => DspFillSpec {
                scheme: None,
                tint_100k: None,
                shade_100k: None,
                srgb: "111827",
                dark_text: false,
            },
            1 => DspFillSpec {
                scheme: None,
                tint_100k: None,
                shade_100k: None,
                srgb: "1E3A8A",
                dark_text: false,
            },
            2 => DspFillSpec {
                scheme: None,
                tint_100k: None,
                shade_100k: None,
                srgb: "0F172A",
                dark_text: false,
            },
            3 => DspFillSpec {
                scheme: None,
                tint_100k: None,
                shade_100k: None,
                srgb: "312E81",
                dark_text: false,
            },
            4 => DspFillSpec {
                scheme: None,
                tint_100k: None,
                shade_100k: None,
                srgb: "14532D",
                dark_text: false,
            },
            _ => DspFillSpec {
                scheme: None,
                tint_100k: None,
                shade_100k: None,
                srgb: "111827",
                dark_text: false,
            },
        },
    }
}

pub(super) fn build_dsp_color_node(
    alloc: &mut NodeIdAllocator,
    spec: DspFillSpec,
    alpha_100k: Option<&str>,
) -> OoxmlNode {
    let mut mods = Vec::new();
    if let Some(t) = spec.tint_100k {
        mods.push(OoxmlNode::Element(a_elem(
            alloc,
            "tint",
            vec![unprefixed("val", t)],
            Vec::new(),
        )));
    }
    if let Some(s) = spec.shade_100k {
        mods.push(OoxmlNode::Element(a_elem(
            alloc,
            "shade",
            vec![unprefixed("val", s)],
            Vec::new(),
        )));
    }
    if let Some(a) = alpha_100k {
        mods.push(OoxmlNode::Element(a_elem(
            alloc,
            "alpha",
            vec![unprefixed("val", a)],
            Vec::new(),
        )));
    }
    let (tag, val) = match spec.scheme {
        Some(scheme) => ("schemeClr", scheme),
        None => ("srgbClr", spec.srgb),
    };
    OoxmlNode::Element(a_elem(alloc, tag, vec![unprefixed("val", val)], mods))
}

pub(super) fn wrap_emu_label_lines(
    label: &str,
    box_w_emu: i64,
    box_h_emu: i64,
) -> (Vec<String>, i64) {
    let clean = label.trim();
    if clean.is_empty() {
        return (Vec::new(), 1000);
    }
    let avail_w = ((box_w_emu as f64) / EMU_PER_PT_F64 - 8.0).max(10.0);
    let avail_h = ((box_h_emu as f64) / EMU_PER_PT_F64 - 6.0).max(8.0);
    let mut size_pt = (avail_h * 0.34).clamp(6.0, 11.0);
    let mut chosen;
    loop {
        let max_chars = ((avail_w / (size_pt * 0.56)).floor() as usize).max(4);
        let mut lines: Vec<String> = Vec::new();
        for raw_line in clean.lines() {
            let mut cur = String::new();
            for word in raw_line.split_whitespace() {
                let cand = if cur.is_empty() {
                    word.to_owned()
                } else {
                    format!("{cur} {word}")
                };
                if cand.chars().count() <= max_chars || cur.is_empty() {
                    cur = cand;
                } else {
                    lines.push(cur);
                    cur = word.to_owned();
                    if lines.len() >= 3 {
                        break;
                    }
                }
            }
            if !cur.is_empty() && lines.len() < 3 {
                lines.push(cur);
            }
            if lines.len() >= 3 {
                break;
            }
        }
        let max_line_chars = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0);
        let fits_w = (max_line_chars as f64) * size_pt * 0.54 <= avail_w + 2.0;
        let fits_h = (lines.len() as f64) * (size_pt * 1.25) <= avail_h + 1.0;
        chosen = lines;
        if (fits_w && fits_h) || size_pt <= 6.0 {
            break;
        }
        size_pt = (size_pt - 1.0).max(6.0);
    }
    let sz_hundredths = (size_pt * 100.0).round() as i64;
    (chosen, sz_hundredths)
}

pub(super) fn format_dsp_node_label(node: &SmartArtNode) -> String {
    if node.children.is_empty() {
        return node.label.clone();
    }
    let sub: Vec<&str> = node
        .children
        .iter()
        .take(2)
        .map(|c| c.label.as_str())
        .collect();
    format!("{}\n{}", node.label, sub.join(" · "))
}

pub(super) fn build_dsp_block_list(nodes: &[SmartArtNode], inner: EmuRect, cv: &mut DspCanvas) {
    let n = nodes.len();
    if n == 0 {
        return;
    }
    let cols = if n <= 2 {
        n
    } else if inner.w >= (inner.h as f64 * 1.15).round() as i64 {
        ((n as f64).sqrt().ceil() as usize).clamp(2, 4)
    } else {
        ((n as f64).sqrt().ceil() as usize).clamp(1, 3)
    };
    let rows = n.div_ceil(cols);
    let gap = (8.0 * EMU_PER_PT_F64).min((inner.w.min(inner.h) as f64) * 0.08);
    let cell_w =
        (((inner.w as f64) - gap * ((cols - 1) as f64)) / (cols as f64)).max(4.0 * EMU_PER_PT_F64);
    let cell_h =
        (((inner.h as f64) - gap * ((rows - 1) as f64)) / (rows as f64)).max(4.0 * EMU_PER_PT_F64);

    for (idx, node) in nodes.iter().enumerate() {
        let r = idx / cols;
        let c = idx % cols;
        let x0 = (inner.x as f64) + (c as f64) * (cell_w + gap);
        let y0 = (inner.y as f64) + (r as f64) * (cell_h + gap);
        let rect = EmuRect::from_bounds(x0, y0, x0 + cell_w, y0 + cell_h);
        cv.push_card(
            &node.id,
            rect,
            "roundRect",
            idx,
            &format_dsp_node_label(node),
        );
    }
}

pub(super) fn build_dsp_process(
    nodes: &[SmartArtNode],
    inner: EmuRect,
    chevron: bool,
    cv: &mut DspCanvas,
) {
    let n = nodes.len();
    if n == 0 {
        return;
    }
    let cols = n.clamp(1, 5);
    let rows = n.div_ceil(cols);
    let gap_x = if chevron {
        ((inner.w as f64) * 0.015).clamp(4.0 * EMU_PER_PT_F64, 10.0 * EMU_PER_PT_F64)
    } else {
        ((inner.w as f64) * 0.04).clamp(10.0 * EMU_PER_PT_F64, 22.0 * EMU_PER_PT_F64)
    };
    let gap_y = 10.0 * EMU_PER_PT_F64;
    let box_w = (((inner.w as f64) - gap_x * ((cols - 1) as f64)) / (cols as f64))
        .max(6.0 * EMU_PER_PT_F64);
    let box_h = (((inner.h as f64) - gap_y * ((rows - 1) as f64)) / (rows as f64))
        .min((inner.h as f64) * 0.72)
        .max(6.0 * EMU_PER_PT_F64);
    let row_y_offset = if rows == 1 {
        0.5 * ((inner.h as f64) - box_h)
    } else {
        0.0
    };
    let prst = if chevron { "chevron" } else { "roundRect" };

    for (idx, node) in nodes.iter().enumerate() {
        let r = idx / cols;
        let c = idx % cols;
        let x0 = (inner.x as f64) + (c as f64) * (box_w + gap_x);
        let y0 = (inner.y as f64) + row_y_offset + (r as f64) * (box_h + gap_y);
        let rect = EmuRect::from_bounds(x0, y0, x0 + box_w, y0 + box_h);
        cv.push_card(&node.id, rect, prst, idx, &format_dsp_node_label(node));
        if !chevron && idx + 1 < n && c + 1 < cols {
            let cy = rect.cy();
            let ax0 = (rect.x + rect.w) as f64 + 2.0 * EMU_PER_PT_F64;
            let ax1 = (rect.x + rect.w) as f64 + gap_x - 2.0 * EMU_PER_PT_F64;
            cv.push_line((ax0, cy), (ax1, cy), true, "19050");
        }
    }
}

pub(super) fn build_dsp_cycle(nodes: &[SmartArtNode], inner: EmuRect, cv: &mut DspCanvas) {
    let n = nodes.len();
    if n == 0 {
        return;
    }
    let cx = inner.cx();
    let cy = inner.cy();
    if n == 1 {
        let w = ((inner.w as f64) * 0.45).max(12.0 * EMU_PER_PT_F64);
        let h = ((inner.h as f64) * 0.36).max(12.0 * EMU_PER_PT_F64);
        let rect = EmuRect::from_bounds(cx - 0.5 * w, cy - 0.5 * h, cx + 0.5 * w, cy + 0.5 * h);
        cv.push_card(
            &nodes[0].id,
            rect,
            "roundRect",
            0,
            &format_dsp_node_label(&nodes[0]),
        );
        return;
    }
    let node_w = ((inner.w as f64) * 0.28).clamp(16.0 * EMU_PER_PT_F64, 96.0 * EMU_PER_PT_F64);
    let node_h = ((inner.h as f64) * 0.22).clamp(14.0 * EMU_PER_PT_F64, 48.0 * EMU_PER_PT_F64);
    let rx =
        (0.5 * (inner.w as f64) - 0.5 * node_w - 4.0 * EMU_PER_PT_F64).max(8.0 * EMU_PER_PT_F64);
    let ry =
        (0.5 * (inner.h as f64) - 0.5 * node_h - 4.0 * EMU_PER_PT_F64).max(8.0 * EMU_PER_PT_F64);

    let mut rects = Vec::with_capacity(n);
    for i in 0..n {
        let theta =
            -std::f64::consts::FRAC_PI_2 + (i as f64) * (2.0 * std::f64::consts::PI / (n as f64));
        let ncx = cx + rx * theta.cos();
        let ncy = cy + ry * theta.sin();
        rects.push(EmuRect::from_bounds(
            ncx - 0.5 * node_w,
            ncy - 0.5 * node_h,
            ncx + 0.5 * node_w,
            ncy + 0.5 * node_h,
        ));
    }
    for i in 0..n {
        let a = (rects[i].cx(), rects[i].cy());
        let b = (rects[(i + 1) % n].cx(), rects[(i + 1) % n].cy());
        let dx = b.0 - a.0;
        let dy = b.1 - a.1;
        let dist = dx.hypot(dy);
        if dist > node_w.min(node_h) {
            let inset = (node_w.min(node_h) * 0.52).min(dist * 0.35);
            let ux = dx / dist;
            let uy = dy / dist;
            cv.push_line(
                (a.0 + ux * inset, a.1 + uy * inset),
                (b.0 - ux * inset, b.1 - uy * inset),
                true,
                "19050",
            );
        }
    }
    for (idx, (node, rect)) in nodes.iter().zip(rects).enumerate() {
        cv.push_card(
            &node.id,
            rect,
            "roundRect",
            idx,
            &format_dsp_node_label(node),
        );
    }
}
