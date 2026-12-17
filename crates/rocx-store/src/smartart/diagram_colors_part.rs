use super::{
    AdjMap, Arc, BTreeMap, BTreeSet, COLORS_URI_PREFIX, CONTENT_TYPE_DIAGRAM_COLORS,
    CONTENT_TYPE_DIAGRAM_DATA, CONTENT_TYPE_DIAGRAM_LAYOUT, CONTENT_TYPE_DIAGRAM_QUICK_STYLE,
    DGM_NS, DOC_MODEL_ID, DSP_NS, ElementMeta, LAYOUT_URI_PREFIX, MAX_SMARTART_DEPTH,
    MAX_SMARTART_LABEL_CHARS, MAX_SMARTART_NODES, NamespaceBinding, NodeIdAllocator, NodeKind,
    OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPart, OoxmlText, PartId, PrefixTag,
    QUICK_STYLE_URI, ST_POSITIVE_COORDINATE_MAX, SmartArtColorPalette, SmartArtLayoutKind,
    SmartArtNode, SmartArtNodeRole, SmartArtSpec, StoreRejection, XmlNamespace, dgm_root_bindings,
    is_valid_xml_text,
};

/// Validates hard SmartArt bounds (`MAX_SMARTART_NODES`, `MAX_SMARTART_DEPTH`, `MAX_SMARTART_LABEL_CHARS`),
/// EMU extents, XML 1.0 safety, and unique non-empty node IDs.
pub(crate) fn validate_smartart_spec(spec: &SmartArtSpec) -> Result<(), StoreRejection> {
    if !(1..=ST_POSITIVE_COORDINATE_MAX).contains(&spec.width_emu)
        || !(1..=ST_POSITIVE_COORDINATE_MAX).contains(&spec.height_emu)
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "SmartArt extent ({}x{}) must be in 1..={ST_POSITIVE_COORDINATE_MAX}",
            spec.width_emu, spec.height_emu
        )));
    }
    let mut total_nodes = 0usize;
    let mut seen_ids = BTreeSet::new();
    for node in &spec.nodes {
        validate_node_recursive(node, 1, &mut total_nodes, &mut seen_ids)?;
    }
    Ok(())
}

pub(super) fn validate_node_recursive<'a>(
    node: &'a SmartArtNode,
    depth: usize,
    total_nodes: &mut usize,
    seen_ids: &mut BTreeSet<&'a str>,
) -> Result<(), StoreRejection> {
    if depth > MAX_SMARTART_DEPTH {
        return Err(StoreRejection::InvalidArgs(format!(
            "SmartArt hierarchy depth exceeds maximum {MAX_SMARTART_DEPTH}"
        )));
    }
    *total_nodes += 1;
    if *total_nodes > MAX_SMARTART_NODES {
        return Err(StoreRejection::InvalidArgs(format!(
            "SmartArt node count exceeds maximum {MAX_SMARTART_NODES}"
        )));
    }
    if node.id.trim().is_empty() || !is_valid_xml_text(&node.id) {
        return Err(StoreRejection::InvalidArgs(
            "SmartArt node id must be non-empty valid XML 1.0 text".to_owned(),
        ));
    }
    if node.id == DOC_MODEL_ID {
        return Err(StoreRejection::InvalidArgs(
            "SmartArt node id conflicts with root document point id".to_owned(),
        ));
    }
    if !seen_ids.insert(node.id.as_str()) {
        return Err(StoreRejection::InvalidArgs(format!(
            "duplicate SmartArt node id `{}`",
            node.id
        )));
    }
    if !is_valid_xml_text(&node.label) {
        return Err(StoreRejection::InvalidArgs(
            "SmartArt node label contains invalid XML 1.0 characters".to_owned(),
        ));
    }
    if node.label.chars().count() > MAX_SMARTART_LABEL_CHARS {
        return Err(StoreRejection::InvalidArgs(format!(
            "SmartArt node label exceeds maximum {MAX_SMARTART_LABEL_CHARS} characters"
        )));
    }
    for child in &node.children {
        validate_node_recursive(child, depth + 1, total_nodes, seen_ids)?;
    }
    Ok(())
}

pub(super) fn dgm_ns() -> XmlNamespace {
    XmlNamespace::from_uri(DGM_NS)
}

pub(super) fn dgm_elem(
    alloc: &mut NodeIdAllocator,
    local: &str,
    attrs: Vec<OoxmlAttribute>,
    bindings: Vec<NamespaceBinding>,
    children: Vec<OoxmlNode>,
) -> Arc<OoxmlElement> {
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::Custom,
        namespace: dgm_ns(),
        local_name: Arc::from(local),
        meta: ElementMeta::from_parts(Some(Arc::from("dgm")), Arc::from(bindings)),
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

pub(super) fn a_elem(
    alloc: &mut NodeIdAllocator,
    local: &str,
    attrs: Vec<OoxmlAttribute>,
    children: Vec<OoxmlNode>,
) -> Arc<OoxmlElement> {
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::A,
        namespace: XmlNamespace::DrawingMl,
        local_name: Arc::from(local),
        meta: None,
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

pub(super) fn dsp_elem(
    alloc: &mut NodeIdAllocator,
    local: &str,
    attrs: Vec<OoxmlAttribute>,
    bindings: Vec<NamespaceBinding>,
    children: Vec<OoxmlNode>,
) -> Arc<OoxmlElement> {
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::Custom,
        namespace: XmlNamespace::from_uri(DSP_NS),
        local_name: Arc::from(local),
        meta: ElementMeta::from_parts(Some(Arc::from("dsp")), Arc::from(bindings)),
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

pub(super) fn unprefixed(local: &str, val: impl Into<Box<str>>) -> OoxmlAttribute {
    OoxmlAttribute::unprefixed(local, val)
}

pub(super) fn layout_uri(layout: SmartArtLayoutKind) -> String {
    format!("{LAYOUT_URI_PREFIX}{}", layout.as_id_str())
}

pub(super) fn colors_uri(palette: SmartArtColorPalette) -> String {
    format!("{COLORS_URI_PREFIX}{}", palette.as_id_str())
}

pub(super) const fn layout_category_token(layout: SmartArtLayoutKind) -> &'static str {
    match layout {
        SmartArtLayoutKind::BasicBlockList | SmartArtLayoutKind::PictureAccentList => "list",
        SmartArtLayoutKind::BasicProcess
        | SmartArtLayoutKind::ChevronProcess
        | SmartArtLayoutKind::VerticalTimeline => "process",
        SmartArtLayoutKind::BasicCycle => "cycle",
        SmartArtLayoutKind::Hierarchy | SmartArtLayoutKind::OrgChart => "hierarchy",
        SmartArtLayoutKind::BasicMatrix => "matrix",
        SmartArtLayoutKind::BasicPyramid => "pyramid",
        SmartArtLayoutKind::RadialVenn => "relationship",
    }
}

pub(super) fn build_pt_text(label: &str, alloc: &mut NodeIdAllocator) -> Arc<OoxmlElement> {
    let mut paragraphs = Vec::new();
    let lines: Vec<&str> = if label.is_empty() {
        vec![""]
    } else {
        label.split('\n').collect()
    };
    for line in lines {
        let needs_preserve =
            line.starts_with(char::is_whitespace) || line.ends_with(char::is_whitespace);
        let t_attrs = if needs_preserve {
            vec![OoxmlAttribute::new(
                XmlNamespace::Xml,
                "space",
                Some(Arc::from("xml")),
                "preserve",
            )]
        } else {
            Vec::new()
        };
        let t_leaf = Arc::new(OoxmlText {
            id: alloc.alloc(),
            value: line.into(),
        });
        let t_el = a_elem(alloc, "t", t_attrs, vec![OoxmlNode::Text(t_leaf)]);
        let r_el = a_elem(alloc, "r", Vec::new(), vec![OoxmlNode::Element(t_el)]);
        let p_el = a_elem(alloc, "p", Vec::new(), vec![OoxmlNode::Element(r_el)]);
        paragraphs.push(OoxmlNode::Element(p_el));
    }
    let mut children = vec![
        OoxmlNode::Element(a_elem(alloc, "bodyPr", Vec::new(), Vec::new())),
        OoxmlNode::Element(a_elem(alloc, "lstStyle", Vec::new(), Vec::new())),
    ];
    children.extend(paragraphs);
    dgm_elem(alloc, "t", Vec::new(), Vec::new(), children)
}

pub(super) fn collect_pts_and_cxns(
    parent_id: &str,
    nodes: &[SmartArtNode],
    pts: &mut Vec<OoxmlNode>,
    cxns: &mut Vec<OoxmlNode>,
    cxn_seq: &mut usize,
    alloc: &mut NodeIdAllocator,
) {
    for (ord, node) in nodes.iter().enumerate() {
        let pr_set = dgm_elem(alloc, "prSet", Vec::new(), Vec::new(), Vec::new());
        let sp_pr = dgm_elem(alloc, "spPr", Vec::new(), Vec::new(), Vec::new());
        let txt = build_pt_text(&node.label, alloc);
        let pt = dgm_elem(
            alloc,
            "pt",
            vec![
                unprefixed("modelId", node.id.as_str()),
                unprefixed("type", node.role.as_ooxml_type()),
            ],
            Vec::new(),
            vec![
                OoxmlNode::Element(pr_set),
                OoxmlNode::Element(sp_pr),
                OoxmlNode::Element(txt),
            ],
        );
        pts.push(OoxmlNode::Element(pt));

        *cxn_seq += 1;
        let cxn = dgm_elem(
            alloc,
            "cxn",
            vec![
                unprefixed("modelId", format!("cxn-{}", *cxn_seq)),
                unprefixed("type", "parOf"),
                unprefixed("srcId", parent_id),
                unprefixed("destId", node.id.as_str()),
                unprefixed("srcOrd", ord.to_string()),
                unprefixed("destOrd", "0"),
            ],
            Vec::new(),
            Vec::new(),
        );
        cxns.push(OoxmlNode::Element(cxn));

        collect_pts_and_cxns(&node.id, &node.children, pts, cxns, cxn_seq, alloc);
    }
}

/// Builds a canonical `word/diagrams/dataN.xml` modeled [`OoxmlPart`], optionally linking a cached `drawingN.xml` via `dsp:dataModelExt`.
#[must_use]
pub(crate) fn build_diagram_data_part_with_drawing(
    part_id: PartId,
    spec: &SmartArtSpec,
    drawing_rel_id: Option<&str>,
) -> OoxmlPart {
    let mut alloc = NodeIdAllocator::new();
    let doc_pr_set = dgm_elem(
        &mut alloc,
        "prSet",
        vec![
            unprefixed("loTypeId", layout_uri(spec.layout)),
            unprefixed("loCatId", layout_category_token(spec.layout)),
            unprefixed("qsTypeId", QUICK_STYLE_URI),
            unprefixed("csTypeId", colors_uri(spec.palette)),
        ],
        Vec::new(),
        Vec::new(),
    );
    let doc_pt = dgm_elem(
        &mut alloc,
        "pt",
        vec![
            unprefixed("modelId", DOC_MODEL_ID),
            unprefixed("type", "doc"),
        ],
        Vec::new(),
        vec![OoxmlNode::Element(doc_pr_set)],
    );
    let mut pts = vec![OoxmlNode::Element(doc_pt)];
    let mut cxns = Vec::new();
    let mut cxn_seq = 0usize;
    collect_pts_and_cxns(
        DOC_MODEL_ID,
        &spec.nodes,
        &mut pts,
        &mut cxns,
        &mut cxn_seq,
        &mut alloc,
    );

    let pt_lst = dgm_elem(&mut alloc, "ptLst", Vec::new(), Vec::new(), pts);
    let cxn_lst = dgm_elem(&mut alloc, "cxnLst", Vec::new(), Vec::new(), cxns);
    let bg = dgm_elem(&mut alloc, "bg", Vec::new(), Vec::new(), Vec::new());
    let whole = dgm_elem(&mut alloc, "whole", Vec::new(), Vec::new(), Vec::new());

    let mut root_children = vec![
        OoxmlNode::Element(pt_lst),
        OoxmlNode::Element(cxn_lst),
        OoxmlNode::Element(bg),
        OoxmlNode::Element(whole),
    ];
    if let Some(rel_id) = drawing_rel_id {
        let model_ext = dsp_elem(
            &mut alloc,
            "dataModelExt",
            vec![unprefixed("relId", rel_id), unprefixed("minVer", DGM_NS)],
            Vec::new(),
            Vec::new(),
        );
        let ext = dgm_elem(
            &mut alloc,
            "ext",
            vec![unprefixed("uri", DSP_NS)],
            Vec::new(),
            vec![OoxmlNode::Element(model_ext)],
        );
        let ext_lst = dgm_elem(
            &mut alloc,
            "extLst",
            Vec::new(),
            Vec::new(),
            vec![OoxmlNode::Element(ext)],
        );
        root_children.push(OoxmlNode::Element(ext_lst));
    }

    let root = dgm_elem(
        &mut alloc,
        "dataModel",
        Vec::new(),
        dgm_root_bindings(drawing_rel_id.is_some()),
        root_children,
    );
    OoxmlPart {
        part_id,
        content_type: CONTENT_TYPE_DIAGRAM_DATA.to_owned(),
        root,
    }
}

pub(super) fn build_empty_sample_data_model(alloc: &mut NodeIdAllocator) -> OoxmlNode {
    let pt_lst = dgm_elem(alloc, "ptLst", Vec::new(), Vec::new(), Vec::new());
    OoxmlNode::Element(dgm_elem(
        alloc,
        "dataModel",
        Vec::new(),
        Vec::new(),
        vec![OoxmlNode::Element(pt_lst)],
    ))
}

/// Builds a canonical `word/diagrams/layoutN.xml` modeled [`OoxmlPart`].
#[must_use]
pub(crate) fn build_diagram_layout_part(part_id: PartId, layout: SmartArtLayoutKind) -> OoxmlPart {
    let mut alloc = NodeIdAllocator::new();
    let title = dgm_elem(
        &mut alloc,
        "title",
        vec![unprefixed("val", layout.as_id_str())],
        Vec::new(),
        Vec::new(),
    );
    let desc = dgm_elem(
        &mut alloc,
        "desc",
        vec![unprefixed(
            "val",
            format!("SmartArt {}", layout.as_id_str()),
        )],
        Vec::new(),
        Vec::new(),
    );
    let cat = dgm_elem(
        &mut alloc,
        "cat",
        vec![
            unprefixed("type", layout_category_token(layout)),
            unprefixed("pri", "1000"),
        ],
        Vec::new(),
        Vec::new(),
    );
    let cat_lst = dgm_elem(
        &mut alloc,
        "catLst",
        Vec::new(),
        Vec::new(),
        vec![OoxmlNode::Element(cat)],
    );
    let samp_dm = build_empty_sample_data_model(&mut alloc);
    let samp = dgm_elem(
        &mut alloc,
        "sampData",
        Vec::new(),
        Vec::new(),
        vec![samp_dm],
    );
    let style_dm = build_empty_sample_data_model(&mut alloc);
    let style_data = dgm_elem(
        &mut alloc,
        "styleData",
        Vec::new(),
        Vec::new(),
        vec![style_dm],
    );
    let clr_dm = build_empty_sample_data_model(&mut alloc);
    let clr_data = dgm_elem(&mut alloc, "clrData", Vec::new(), Vec::new(), vec![clr_dm]);
    let layout_node = dgm_elem(
        &mut alloc,
        "layoutNode",
        vec![unprefixed("name", "diagram")],
        Vec::new(),
        Vec::new(),
    );

    let root = dgm_elem(
        &mut alloc,
        "layoutDef",
        vec![unprefixed("uniqueId", layout_uri(layout))],
        dgm_root_bindings(false),
        vec![
            OoxmlNode::Element(title),
            OoxmlNode::Element(desc),
            OoxmlNode::Element(cat_lst),
            OoxmlNode::Element(samp),
            OoxmlNode::Element(style_data),
            OoxmlNode::Element(clr_data),
            OoxmlNode::Element(layout_node),
        ],
    );
    OoxmlPart {
        part_id,
        content_type: CONTENT_TYPE_DIAGRAM_LAYOUT.to_owned(),
        root,
    }
}

pub(super) fn palette_scheme_entries(
    palette: SmartArtColorPalette,
) -> Vec<(&'static str, &'static str)> {
    match palette {
        SmartArtColorPalette::Accent1 => vec![("scheme", "accent1")],
        SmartArtColorPalette::Colorful => vec![
            ("scheme", "accent1"),
            ("scheme", "accent2"),
            ("scheme", "accent3"),
            ("scheme", "accent4"),
            ("scheme", "accent5"),
            ("scheme", "accent6"),
        ],
        SmartArtColorPalette::Accent2 => vec![("scheme", "accent2")],
        SmartArtColorPalette::Accent3 => vec![("scheme", "accent3")],
        SmartArtColorPalette::Monochrome => {
            vec![("srgb", "4B5563"), ("srgb", "6B7280"), ("srgb", "9CA3AF")]
        }
        SmartArtColorPalette::HighContrast => {
            vec![("srgb", "111827"), ("srgb", "1E3A8A"), ("srgb", "0F172A")]
        }
    }
}

/// Builds a canonical `word/diagrams/colorsN.xml` modeled [`OoxmlPart`].
#[must_use]
pub(crate) fn build_diagram_colors_part(
    part_id: PartId,
    palette: SmartArtColorPalette,
) -> OoxmlPart {
    let mut alloc = NodeIdAllocator::new();
    let title = dgm_elem(
        &mut alloc,
        "title",
        vec![unprefixed("val", palette.as_id_str())],
        Vec::new(),
        Vec::new(),
    );
    let desc = dgm_elem(
        &mut alloc,
        "desc",
        vec![unprefixed(
            "val",
            format!("SmartArt palette {}", palette.as_id_str()),
        )],
        Vec::new(),
        Vec::new(),
    );
    let cat = dgm_elem(
        &mut alloc,
        "cat",
        vec![
            unprefixed("type", palette.as_id_str()),
            unprefixed("pri", "1000"),
        ],
        Vec::new(),
        Vec::new(),
    );
    let cat_lst = dgm_elem(
        &mut alloc,
        "catLst",
        Vec::new(),
        Vec::new(),
        vec![OoxmlNode::Element(cat)],
    );

    let fill_entries: Vec<OoxmlNode> = palette_scheme_entries(palette)
        .into_iter()
        .map(|(kind, val)| {
            let tag = if kind == "srgb" {
                "srgbClr"
            } else {
                "schemeClr"
            };
            OoxmlNode::Element(a_elem(
                &mut alloc,
                tag,
                vec![unprefixed("val", val)],
                Vec::new(),
            ))
        })
        .collect();
    let fill_clr_lst = dgm_elem(
        &mut alloc,
        "fillClrLst",
        vec![unprefixed("meth", "repeat")],
        Vec::new(),
        fill_entries,
    );
    let lin_scheme = OoxmlNode::Element(a_elem(
        &mut alloc,
        "schemeClr",
        vec![unprefixed("val", "lt1")],
        Vec::new(),
    ));
    let lin_clr_lst = dgm_elem(
        &mut alloc,
        "linClrLst",
        vec![unprefixed("meth", "repeat")],
        Vec::new(),
        vec![lin_scheme],
    );
    let tx_scheme = OoxmlNode::Element(a_elem(
        &mut alloc,
        "schemeClr",
        vec![unprefixed("val", "lt1")],
        Vec::new(),
    ));
    let tx_fill_clr_lst = dgm_elem(
        &mut alloc,
        "txFillClrLst",
        vec![unprefixed("meth", "repeat")],
        Vec::new(),
        vec![tx_scheme],
    );
    let style_lbl = dgm_elem(
        &mut alloc,
        "styleLbl",
        vec![unprefixed("name", "node0")],
        Vec::new(),
        vec![
            OoxmlNode::Element(fill_clr_lst),
            OoxmlNode::Element(lin_clr_lst),
            OoxmlNode::Element(tx_fill_clr_lst),
        ],
    );

    let root = dgm_elem(
        &mut alloc,
        "colorsDef",
        vec![unprefixed("uniqueId", colors_uri(palette))],
        dgm_root_bindings(false),
        vec![
            OoxmlNode::Element(title),
            OoxmlNode::Element(desc),
            OoxmlNode::Element(cat_lst),
            OoxmlNode::Element(style_lbl),
        ],
    );
    OoxmlPart {
        part_id,
        content_type: CONTENT_TYPE_DIAGRAM_COLORS.to_owned(),
        root,
    }
}

/// Builds a canonical `word/diagrams/quickStyleN.xml` modeled [`OoxmlPart`].
#[must_use]
pub(crate) fn build_diagram_quick_style_part(part_id: PartId) -> OoxmlPart {
    let mut alloc = NodeIdAllocator::new();
    let title = dgm_elem(
        &mut alloc,
        "title",
        vec![unprefixed("val", "Simple Fill")],
        Vec::new(),
        Vec::new(),
    );
    let desc = dgm_elem(
        &mut alloc,
        "desc",
        vec![unprefixed("val", "Simple flat SmartArt style")],
        Vec::new(),
        Vec::new(),
    );
    let cat = dgm_elem(
        &mut alloc,
        "cat",
        vec![unprefixed("type", "simple"), unprefixed("pri", "1000")],
        Vec::new(),
        Vec::new(),
    );
    let cat_lst = dgm_elem(
        &mut alloc,
        "catLst",
        Vec::new(),
        Vec::new(),
        vec![OoxmlNode::Element(cat)],
    );
    let style_ref = |a: &mut NodeIdAllocator, name: &str, idx: &str, clr: &str| {
        let scheme = a_elem(a, "schemeClr", vec![unprefixed("val", clr)], Vec::new());
        OoxmlNode::Element(dgm_elem(
            a,
            name,
            vec![unprefixed("idx", idx)],
            Vec::new(),
            vec![OoxmlNode::Element(scheme)],
        ))
    };
    let ln_ref = style_ref(&mut alloc, "lnRef", "1", "dk1");
    let fill_ref = style_ref(&mut alloc, "fillRef", "2", "accent1");
    let effect_ref = style_ref(&mut alloc, "effectRef", "0", "accent1");
    let font_ref = style_ref(&mut alloc, "fontRef", "minor", "tx1");
    let style = dgm_elem(
        &mut alloc,
        "style",
        Vec::new(),
        Vec::new(),
        vec![ln_ref, fill_ref, effect_ref, font_ref],
    );
    let style_lbl = dgm_elem(
        &mut alloc,
        "styleLbl",
        vec![unprefixed("name", "node0")],
        Vec::new(),
        vec![OoxmlNode::Element(style)],
    );
    let root = dgm_elem(
        &mut alloc,
        "styleDef",
        vec![unprefixed("uniqueId", QUICK_STYLE_URI)],
        dgm_root_bindings(false),
        vec![
            OoxmlNode::Element(title),
            OoxmlNode::Element(desc),
            OoxmlNode::Element(cat_lst),
            OoxmlNode::Element(style_lbl),
        ],
    );
    OoxmlPart {
        part_id,
        content_type: CONTENT_TYPE_DIAGRAM_QUICK_STYLE.to_owned(),
        root,
    }
}

pub(super) fn is_dgm_elem(elem: &OoxmlElement, local: &str) -> bool {
    elem.local_name.as_ref() == local && elem.namespace.as_str() == DGM_NS
}

pub(super) fn find_dgm_child<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| is_dgm_elem(e, local))
        .map(Arc::as_ref)
}

pub(super) fn extract_pt_label(pt: &OoxmlElement) -> String {
    let Some(t_container) = find_dgm_child(pt, "t") else {
        return String::new();
    };
    let mut paragraphs = Vec::new();
    for child in &t_container.children {
        if let Some(p) = child.as_element()
            && p.namespace == XmlNamespace::DrawingMl
            && p.local_name.as_ref() == "p"
        {
            let mut line = String::new();
            collect_dml_text_into(p, &mut line);
            paragraphs.push(line);
        }
    }
    let joined = if paragraphs.is_empty() {
        let mut fallback = String::new();
        collect_dml_text_into(t_container, &mut fallback);
        fallback
    } else {
        paragraphs.join("\n")
    };
    joined.chars().take(MAX_SMARTART_LABEL_CHARS).collect()
}

pub(super) fn collect_dml_text_into(elem: &OoxmlElement, out: &mut String) {
    for child in &elem.children {
        match child {
            OoxmlNode::Text(t) => out.push_str(&t.value),
            OoxmlNode::Element(ce) => {
                if ce.namespace == XmlNamespace::DrawingMl && ce.local_name.as_ref() == "br" {
                    out.push('\n');
                } else {
                    collect_dml_text_into(ce, out);
                }
            }
        }
    }
}

pub(super) fn build_smartart_subtree(
    id: &str,
    depth: usize,
    total_count: &mut usize,
    points: &BTreeMap<String, (String, SmartArtNodeRole)>,
    adj: &AdjMap,
    visited: &mut BTreeSet<String>,
) -> Option<SmartArtNode> {
    if depth > MAX_SMARTART_DEPTH || *total_count >= MAX_SMARTART_NODES {
        return None;
    }
    if !visited.insert(id.to_owned()) {
        return None;
    }
    let (label, role) = points.get(id)?.clone();
    *total_count += 1;

    let mut children = Vec::new();
    if depth < MAX_SMARTART_DEPTH
        && let Some(edges) = adj.get(id)
    {
        for (_, _, dest_id) in edges {
            if *total_count >= MAX_SMARTART_NODES {
                break;
            }
            if let Some(child_node) =
                build_smartart_subtree(dest_id, depth + 1, total_count, points, adj, visited)
            {
                children.push(child_node);
            }
        }
    }

    Some(SmartArtNode {
        id: id.to_owned(),
        label,
        role,
        children,
    })
}
