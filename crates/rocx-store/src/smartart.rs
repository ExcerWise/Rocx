//! OOXML DrawingML Diagram / SmartArt (`dgm:`) store model, bounded serializers, and cycle-safe parsers.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rocx_contracts::{NodeId, PartId, ResourceLimits, SmartArtColorPalette, SmartArtLayoutKind};
use serde::{Deserialize, Serialize};

use crate::errors::{StoreRejection, WarningCollector};
use crate::namespaces::{DGM_NS, PrefixTag, XmlNamespace};
use crate::opc::{
    CONTENT_TYPE_DIAGRAM_COLORS, CONTENT_TYPE_DIAGRAM_DATA, CONTENT_TYPE_DIAGRAM_LAYOUT,
    CONTENT_TYPE_DIAGRAM_QUICK_STYLE,
};
use crate::ops::find_element_in_part;
use crate::package::OoxmlPackage;
use crate::tree::{
    ElementMeta, NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPart,
    OoxmlText, build_ooxml_part,
};
use crate::xml::{NamespaceBinding, read_xml_bounded};
use crate::xml_util::{is_valid_xml_text, parse_i64_bytes};

/// Hard maximum total nodes allowed in a single SmartArt diagram.
pub const MAX_SMARTART_NODES: usize = 64;
/// Hard maximum hierarchy depth allowed in a single SmartArt diagram (`1..=6`).
pub const MAX_SMARTART_DEPTH: usize = 6;
/// Hard maximum character count allowed per SmartArt node label.
pub const MAX_SMARTART_LABEL_CHARS: usize = 256;

/// Default SmartArt diagram width in EMUs (`5.0 in`).
pub const DEFAULT_SMARTART_WIDTH_EMU: i64 = 4_572_000;
/// Default SmartArt diagram height in EMUs (`3.0 in`).
pub const DEFAULT_SMARTART_HEIGHT_EMU: i64 = 2_743_200;

const ST_POSITIVE_COORDINATE_MAX: i64 = 27_273_042_316_900;
const DOC_MODEL_ID: &str = "{00000000-0000-4000-8000-000000000000}";
const LAYOUT_URI_PREFIX: &str = "urn:rocx:smartart:layout:";
const COLORS_URI_PREFIX: &str = "urn:rocx:smartart:colors:";
const QUICK_STYLE_URI: &str = "urn:rocx:smartart:quickstyle:simple1";

/// One hierarchical node inside a SmartArt diagram (`<dgm:pt>` + `<dgm:cxn>` tree).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SmartArtNode {
    /// Stable per-diagram node identifier (`dgm:pt/@modelId`).
    pub id: String,
    /// Display label text (`dgm:t//a:t`).
    pub label: String,
    /// Child nodes ordered by `srcOrd`.
    pub children: Vec<SmartArtNode>,
}

/// Complete SmartArt diagram model for authoring and inspection (`word/diagrams/*`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SmartArtSpec {
    /// Layout family (`basicBlockList`, `basicProcess`, `basicCycle`, `hierarchy`, `basicMatrix`, `basicPyramid`).
    pub layout: SmartArtLayoutKind,
    /// Colorway theme palette (`accent1`, `colorful`, `accent2`, `accent3`, `monochrome`, `highContrast`).
    pub palette: SmartArtColorPalette,
    /// Diagram width in EMUs (`1..=27_273_042_316_900`).
    pub width_emu: i64,
    /// Diagram height in EMUs (`1..=27_273_042_316_900`).
    pub height_emu: i64,
    /// Top-level diagram nodes.
    pub nodes: Vec<SmartArtNode>,
}

impl Default for SmartArtSpec {
    fn default() -> Self {
        Self {
            layout: SmartArtLayoutKind::BasicBlockList,
            palette: SmartArtColorPalette::Accent1,
            width_emu: DEFAULT_SMARTART_WIDTH_EMU,
            height_emu: DEFAULT_SMARTART_HEIGHT_EMU,
            nodes: vec![
                SmartArtNode {
                    id: "n1".to_owned(),
                    label: "Step 1".to_owned(),
                    children: Vec::new(),
                },
                SmartArtNode {
                    id: "n2".to_owned(),
                    label: "Step 2".to_owned(),
                    children: Vec::new(),
                },
                SmartArtNode {
                    id: "n3".to_owned(),
                    label: "Step 3".to_owned(),
                    children: Vec::new(),
                },
            ],
        }
    }
}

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

fn validate_node_recursive<'a>(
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

fn dgm_ns() -> XmlNamespace {
    XmlNamespace::from_uri(DGM_NS)
}

fn dgm_elem(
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

fn a_elem(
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

fn dgm_root_bindings() -> Vec<NamespaceBinding> {
    vec![
        NamespaceBinding {
            prefix: "dgm".to_owned(),
            namespace: dgm_ns(),
        },
        NamespaceBinding {
            prefix: "a".to_owned(),
            namespace: XmlNamespace::DrawingMl,
        },
    ]
}

fn unprefixed(local: &str, val: impl Into<Box<str>>) -> OoxmlAttribute {
    OoxmlAttribute::unprefixed(local, val)
}

fn layout_uri(layout: SmartArtLayoutKind) -> String {
    format!("{LAYOUT_URI_PREFIX}{}", layout.as_id_str())
}

fn colors_uri(palette: SmartArtColorPalette) -> String {
    format!("{COLORS_URI_PREFIX}{}", palette.as_id_str())
}

const fn layout_category_token(layout: SmartArtLayoutKind) -> &'static str {
    match layout {
        SmartArtLayoutKind::BasicBlockList => "list",
        SmartArtLayoutKind::BasicProcess => "process",
        SmartArtLayoutKind::BasicCycle => "cycle",
        SmartArtLayoutKind::Hierarchy => "hierarchy",
        SmartArtLayoutKind::BasicMatrix => "matrix",
        SmartArtLayoutKind::BasicPyramid => "pyramid",
    }
}

fn build_pt_text(label: &str, alloc: &mut NodeIdAllocator) -> Arc<OoxmlElement> {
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

fn collect_pts_and_cxns(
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
                unprefixed("type", "node"),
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

/// Builds a canonical `word/diagrams/dataN.xml` modeled [`OoxmlPart`].
#[must_use]
pub(crate) fn build_diagram_data_part(part_id: PartId, spec: &SmartArtSpec) -> OoxmlPart {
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

    let root = dgm_elem(
        &mut alloc,
        "dataModel",
        Vec::new(),
        dgm_root_bindings(),
        vec![
            OoxmlNode::Element(pt_lst),
            OoxmlNode::Element(cxn_lst),
            OoxmlNode::Element(bg),
            OoxmlNode::Element(whole),
        ],
    );
    OoxmlPart {
        part_id,
        content_type: CONTENT_TYPE_DIAGRAM_DATA.to_owned(),
        root,
    }
}

fn build_empty_sample_data_model(alloc: &mut NodeIdAllocator) -> OoxmlNode {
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
        dgm_root_bindings(),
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

fn palette_scheme_entries(palette: SmartArtColorPalette) -> Vec<(&'static str, &'static str)> {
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
        dgm_root_bindings(),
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
        dgm_root_bindings(),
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

fn is_dgm_elem(elem: &OoxmlElement, local: &str) -> bool {
    elem.local_name.as_ref() == local && elem.namespace.as_str() == DGM_NS
}

fn find_dgm_child<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| is_dgm_elem(e, local))
        .map(Arc::as_ref)
}

fn extract_pt_label(pt: &OoxmlElement) -> String {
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

fn collect_dml_text_into(elem: &OoxmlElement, out: &mut String) {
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

type AdjMap = BTreeMap<String, Vec<(i64, usize, String)>>;

fn build_smartart_subtree(
    id: &str,
    depth: usize,
    total_count: &mut usize,
    points: &BTreeMap<String, String>,
    adj: &AdjMap,
    visited: &mut BTreeSet<String>,
) -> Option<SmartArtNode> {
    if depth > MAX_SMARTART_DEPTH || *total_count >= MAX_SMARTART_NODES {
        return None;
    }
    if !visited.insert(id.to_owned()) {
        return None;
    }
    let label = points.get(id)?.clone();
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
        children,
    })
}

struct ParsedDataPoints {
    doc_ids: BTreeSet<String>,
    pt_order: Vec<String>,
    points: BTreeMap<String, String>,
    doc_lo_type: Option<String>,
    doc_lo_cat: Option<String>,
    doc_cs_type: Option<String>,
    doc_cs_cat: Option<String>,
}

fn record_doc_pr_set_hints(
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

fn collect_diagram_points(pt_lst: Option<&OoxmlElement>) -> ParsedDataPoints {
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
            pt_order.push(model_id.to_owned());
            points.insert(model_id.to_owned(), extract_pt_label(pt));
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

fn collect_par_of_edges(
    cxn_lst: Option<&OoxmlElement>,
    points: &BTreeMap<String, String>,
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

fn match_layout_token(token: &str) -> Option<SmartArtLayoutKind> {
    let tail = token.rsplit(['/', ':']).next().unwrap_or(token).trim();
    if let Some(exact) = SmartArtLayoutKind::from_id_str(tail) {
        return Some(exact);
    }
    let lower = token.to_ascii_lowercase();
    if lower.contains("pyramid") {
        Some(SmartArtLayoutKind::BasicPyramid)
    } else if lower.contains("matrix") {
        Some(SmartArtLayoutKind::BasicMatrix)
    } else if lower.contains("hierarchy") || lower.contains("orgchart") {
        Some(SmartArtLayoutKind::Hierarchy)
    } else if lower.contains("cycle") {
        Some(SmartArtLayoutKind::BasicCycle)
    } else if lower.contains("process") || lower.contains("chevron") {
        Some(SmartArtLayoutKind::BasicProcess)
    } else if lower.contains("list") || lower.contains("block") {
        Some(SmartArtLayoutKind::BasicBlockList)
    } else {
        None
    }
}

fn match_palette_token(token: &str) -> Option<SmartArtColorPalette> {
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

fn find_cat_lst_match<T>(root: &OoxmlElement, matcher: fn(&str) -> Option<T>) -> Option<T> {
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

fn resolve_layout_from_parts(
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

fn resolve_palette_from_parts(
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

fn resolve_rel_part<'a>(
    pkg: &'a OoxmlPackage,
    owner_part: &PartId,
    rel_ids: &OoxmlElement,
    attr_local: &str,
) -> Option<&'a OoxmlPart> {
    let rid = rel_ids.attr(&XmlNamespace::Rels, attr_local)?;
    let rel = pkg.relationships().find_by_id(Some(owner_part), rid)?;
    let target = rel.resolved_target.as_ref()?;
    pkg.part(target)
}

fn find_extent_emu(drawing: &OoxmlElement) -> (i64, i64) {
    let mut stack = vec![drawing];
    while let Some(cur) = stack.pop() {
        if cur.namespace == XmlNamespace::Wp
            && cur.local_name.as_ref() == "extent"
            && let (Some(cx), Some(cy)) = (
                cur.attr(&XmlNamespace::None, "cx")
                    .and_then(|v| parse_i64_bytes(v.as_bytes())),
                cur.attr(&XmlNamespace::None, "cy")
                    .and_then(|v| parse_i64_bytes(v.as_bytes())),
            )
            && cx > 0
            && cy > 0
        {
            return (cx, cy);
        }
        for child in cur.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push(ce);
            }
        }
    }
    (DEFAULT_SMARTART_WIDTH_EMU, DEFAULT_SMARTART_HEIGHT_EMU)
}

/// Reads and decodes a SmartArt diagram (`<dgm:relIds>`) from `drawing_id` in `part_id`.
#[must_use]
pub fn read_smartart_spec(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    drawing_id: NodeId,
) -> Option<SmartArtSpec> {
    let part = pkg.part(part_id)?;
    let drawing = find_element_in_part(part, drawing_id)?;
    let rel_ids = find_dgm_rel_ids(drawing)?;
    let data_part = resolve_rel_part(pkg, part_id, rel_ids, "dm")?;
    let layout_part = resolve_rel_part(pkg, part_id, rel_ids, "lo");
    let colors_part = resolve_rel_part(pkg, part_id, rel_ids, "cs");

    let (width_emu, height_emu) = find_extent_emu(drawing);
    let layout = resolve_layout_from_parts(data_part, layout_part);
    let palette = resolve_palette_from_parts(data_part, colors_part);
    let nodes = parse_diagram_data_part(data_part);

    Some(SmartArtSpec {
        layout,
        palette,
        width_emu,
        height_emu,
        nodes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_locat_cscat_when_lotype_cstype_unrecognized_and_scans_all_cats() {
        let cat_layout = r#"<dgm:layoutDef xmlns:dgm="http://schemas.openxmlformats.org/drawingml/2006/diagram" uniqueId="urn:vendor:custom99"><dgm:title val="Custom Visual"/><dgm:catLst><dgm:cat type="vendorGroup" pri="1000"/><dgm:cat type="pyramid" pri="2000"/></dgm:catLst></dgm:layoutDef>"#;
        let cat_colors = r#"<dgm:colorsDef xmlns:dgm="http://schemas.openxmlformats.org/drawingml/2006/diagram" uniqueId="urn:vendor:pal99"><dgm:title val="Neutral Set"/><dgm:catLst><dgm:cat type="vendorSet" pri="1000"/><dgm:cat type="monochrome" pri="2000"/></dgm:catLst></dgm:colorsDef>"#;
        let cat_data = r#"<dgm:dataModel xmlns:dgm="http://schemas.openxmlformats.org/drawingml/2006/diagram"><dgm:ptLst><dgm:pt modelId="{0}" type="doc"><dgm:prSet loTypeId="urn:vendor:custom99" csTypeId="urn:vendor:pal99"/></dgm:pt></dgm:ptLst><dgm:cxnLst/></dgm:dataModel>"#;

        let mut warnings = WarningCollector::new(8);
        let dp = build_ooxml_part(
            PartId::new("word/diagrams/data1.xml").unwrap(),
            CONTENT_TYPE_DIAGRAM_DATA,
            &read_xml_bounded(cat_data.as_bytes(), &ResourceLimits::DEFAULT).unwrap(),
            &mut warnings,
        )
        .unwrap();
        let lp = build_ooxml_part(
            PartId::new("word/diagrams/layout1.xml").unwrap(),
            CONTENT_TYPE_DIAGRAM_LAYOUT,
            &read_xml_bounded(cat_layout.as_bytes(), &ResourceLimits::DEFAULT).unwrap(),
            &mut warnings,
        )
        .unwrap();
        let cp = build_ooxml_part(
            PartId::new("word/diagrams/colors1.xml").unwrap(),
            CONTENT_TYPE_DIAGRAM_COLORS,
            &read_xml_bounded(cat_colors.as_bytes(), &ResourceLimits::DEFAULT).unwrap(),
            &mut warnings,
        )
        .unwrap();

        assert_eq!(
            resolve_layout_from_parts(&dp, Some(&lp)),
            SmartArtLayoutKind::BasicPyramid
        );
        assert_eq!(
            resolve_palette_from_parts(&dp, Some(&cp)),
            SmartArtColorPalette::Monochrome
        );

        let cat_only_data = r#"<dgm:dataModel xmlns:dgm="http://schemas.openxmlformats.org/drawingml/2006/diagram"><dgm:ptLst><dgm:pt modelId="{0}" type="doc"><dgm:prSet loTypeId="urn:microsoft.com/office/officeart/2005/8/layout/radial2" loCatId="cycle" csTypeId="urn:microsoft.com/office/officeart/2005/8/colors/accent4_1" csCatId="colorful"/></dgm:pt></dgm:ptLst><dgm:cxnLst/></dgm:dataModel>"#;
        let dp2 = build_ooxml_part(
            PartId::new("word/diagrams/data2.xml").unwrap(),
            CONTENT_TYPE_DIAGRAM_DATA,
            &read_xml_bounded(cat_only_data.as_bytes(), &ResourceLimits::DEFAULT).unwrap(),
            &mut warnings,
        )
        .unwrap();
        assert_eq!(
            resolve_layout_from_parts(&dp2, None),
            SmartArtLayoutKind::BasicCycle
        );
        assert_eq!(
            resolve_palette_from_parts(&dp2, None),
            SmartArtColorPalette::Colorful
        );
    }
}
