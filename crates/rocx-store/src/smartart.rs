//! OOXML DrawingML Diagram / SmartArt (`dgm:`) store model, bounded serializers, and cycle-safe parsers.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rocx_contracts::{NodeId, PartId, ResourceLimits, SmartArtColorPalette, SmartArtLayoutKind};
use serde::{Deserialize, Serialize};

use crate::errors::{StoreRejection, WarningCollector};
use crate::namespaces::{DGM_NS, DSP_NS, PrefixTag, XmlNamespace};
use crate::opc::{
    CONTENT_TYPE_DIAGRAM_COLORS, CONTENT_TYPE_DIAGRAM_DATA, CONTENT_TYPE_DIAGRAM_DRAWING,
    CONTENT_TYPE_DIAGRAM_LAYOUT, CONTENT_TYPE_DIAGRAM_QUICK_STYLE, REL_TYPE_DIAGRAM_DRAWING,
    TargetMode,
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

/// Semantic role of a node inside a SmartArt diagram (`<dgm:pt/@type>`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum SmartArtNodeRole {
    /// Standard hierarchical or peer diagram node (`type="node"`, default).
    #[default]
    Subordinate = 0,
    /// Organization-chart assistant node (`type="asst"`).
    Assistant = 1,
}

impl SmartArtNodeRole {
    /// Returns the canonical OOXML `<dgm:pt/@type>` token (`"node"` or `"asst"`).
    #[must_use]
    pub const fn as_ooxml_type(self) -> &'static str {
        match self {
            Self::Subordinate => "node",
            Self::Assistant => "asst",
        }
    }

    /// Parses a role identifier string (`"assistant"`/`"asst"` vs `"subordinate"`/`"node"`).
    #[must_use]
    pub fn from_role_str(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "subordinate" | "node" | "normal" => Some(Self::Subordinate),
            "assistant" | "asst" => Some(Self::Assistant),
            _ => None,
        }
    }
}

/// One hierarchical node inside a SmartArt diagram (`<dgm:pt>` + `<dgm:cxn>` tree).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SmartArtNode {
    /// Stable per-diagram node identifier (`dgm:pt/@modelId`).
    pub id: String,
    /// Display label text (`dgm:t//a:t`).
    pub label: String,
    /// Node role (`Subordinate` by default, or `Assistant` for org charts).
    #[serde(default)]
    pub role: SmartArtNodeRole,
    /// Child nodes ordered by `srcOrd`.
    pub children: Vec<SmartArtNode>,
}

/// Complete SmartArt diagram model for authoring and inspection (`word/diagrams/*`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SmartArtSpec {
    /// Layout family (e.g., `basicBlockList`, `basicProcess`, `orgChart`, `radialVenn`).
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
                    role: SmartArtNodeRole::Subordinate,
                    children: Vec::new(),
                },
                SmartArtNode {
                    id: "n2".to_owned(),
                    label: "Step 2".to_owned(),
                    role: SmartArtNodeRole::Subordinate,
                    children: Vec::new(),
                },
                SmartArtNode {
                    id: "n3".to_owned(),
                    label: "Step 3".to_owned(),
                    role: SmartArtNodeRole::Subordinate,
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

fn dgm_root_bindings(include_dsp: bool) -> Vec<NamespaceBinding> {
    let mut out = vec![
        NamespaceBinding {
            prefix: "dgm".to_owned(),
            namespace: dgm_ns(),
        },
        NamespaceBinding {
            prefix: "a".to_owned(),
            namespace: XmlNamespace::DrawingMl,
        },
    ];
    if include_dsp {
        out.push(NamespaceBinding {
            prefix: "dsp".to_owned(),
            namespace: XmlNamespace::from_uri(DSP_NS),
        });
    }
    out
}

fn dsp_elem(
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
            vec![
                unprefixed("relId", rel_id),
                unprefixed("minVer", DGM_NS),
            ],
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

struct ParsedDataPoints {
    doc_ids: BTreeSet<String>,
    pt_order: Vec<String>,
    points: BTreeMap<String, (String, SmartArtNodeRole)>,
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

fn collect_par_of_edges(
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

fn match_layout_token(token: &str) -> Option<SmartArtLayoutKind> {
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
    if rel.target_mode != TargetMode::Internal {
        return None;
    }
    let target = rel.resolved_target.as_ref()?;
    pkg.part(target)
}

fn find_data_model_ext_el(root: &OoxmlElement) -> Option<&OoxmlElement> {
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

fn part_numeric_suffix(part_id: &PartId) -> Option<u32> {
    let stem = part_id
        .as_str()
        .rsplit('/')
        .next()?
        .strip_suffix(".xml")?;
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

const EMU_PER_PT_F64: f64 = 12_700.0;

#[derive(Clone, Copy)]
struct EmuRect {
    x: i64,
    y: i64,
    w: i64,
    h: i64,
}

impl EmuRect {
    fn from_bounds(x0: f64, y0: f64, x1: f64, y1: f64) -> Self {
        let rx0 = x0.round() as i64;
        let ry0 = y0.round() as i64;
        let rw = (x1 - x0).round().max(1.0) as i64;
        let rh = (y1 - y0).round().max(1.0) as i64;
        Self {
            x: rx0,
            y: ry0,
            w: rw,
            h: rh,
        }
    }

    fn cx(self) -> f64 {
        (self.x as f64) + 0.5 * (self.w as f64)
    }

    fn cy(self) -> f64 {
        (self.y as f64) + 0.5 * (self.h as f64)
    }
}

#[derive(Clone, Copy)]
struct DspFillSpec {
    scheme: Option<&'static str>,
    tint_100k: Option<&'static str>,
    shade_100k: Option<&'static str>,
    srgb: &'static str,
    dark_text: bool,
}

const fn palette_fill_spec(palette: SmartArtColorPalette, index: usize) -> DspFillSpec {
    let slot = index % 6;
    match palette {
        SmartArtColorPalette::Accent1 => match slot {
            0 => DspFillSpec { scheme: Some("accent1"), tint_100k: None, shade_100k: None, srgb: "4472C4", dark_text: false },
            1 => DspFillSpec { scheme: Some("accent1"), tint_100k: Some("CCCCCC"), shade_100k: None, srgb: "698ED0", dark_text: true },
            2 => DspFillSpec { scheme: Some("accent1"), tint_100k: None, shade_100k: Some("D9000"), srgb: "3A61A7", dark_text: false },
            3 => DspFillSpec { scheme: Some("accent1"), tint_100k: Some("99999"), shade_100k: None, srgb: "8FAADC", dark_text: true },
            4 => DspFillSpec { scheme: Some("accent1"), tint_100k: None, shade_100k: Some("B3000"), srgb: "305089", dark_text: false },
            _ => DspFillSpec { scheme: Some("accent1"), tint_100k: Some("66666"), shade_100k: None, srgb: "B4C7E7", dark_text: true },
        },
        SmartArtColorPalette::Colorful => match slot {
            0 => DspFillSpec { scheme: Some("accent1"), tint_100k: None, shade_100k: None, srgb: "4472C4", dark_text: false },
            1 => DspFillSpec { scheme: Some("accent2"), tint_100k: None, shade_100k: None, srgb: "ED7D31", dark_text: false },
            2 => DspFillSpec { scheme: Some("accent3"), tint_100k: None, shade_100k: None, srgb: "70AD47", dark_text: false },
            3 => DspFillSpec { scheme: Some("accent4"), tint_100k: None, shade_100k: None, srgb: "FFC000", dark_text: true },
            4 => DspFillSpec { scheme: Some("accent5"), tint_100k: None, shade_100k: None, srgb: "5B9BD5", dark_text: false },
            _ => DspFillSpec { scheme: Some("accent6"), tint_100k: None, shade_100k: None, srgb: "A5A5A5", dark_text: true },
        },
        SmartArtColorPalette::Accent2 => match slot {
            0 => DspFillSpec { scheme: Some("accent2"), tint_100k: None, shade_100k: None, srgb: "ED7D31", dark_text: false },
            1 => DspFillSpec { scheme: Some("accent2"), tint_100k: Some("CCCCCC"), shade_100k: None, srgb: "F1975A", dark_text: true },
            2 => DspFillSpec { scheme: Some("accent2"), tint_100k: None, shade_100k: Some("D9000"), srgb: "C96A2A", dark_text: false },
            3 => DspFillSpec { scheme: Some("accent2"), tint_100k: Some("99999"), shade_100k: None, srgb: "F4B183", dark_text: true },
            4 => DspFillSpec { scheme: Some("accent2"), tint_100k: None, shade_100k: Some("B3000"), srgb: "A65722", dark_text: false },
            _ => DspFillSpec { scheme: Some("accent2"), tint_100k: Some("66666"), shade_100k: None, srgb: "F8CBAD", dark_text: true },
        },
        SmartArtColorPalette::Accent3 => match slot {
            0 => DspFillSpec { scheme: Some("accent3"), tint_100k: None, shade_100k: None, srgb: "70AD47", dark_text: false },
            1 => DspFillSpec { scheme: Some("accent3"), tint_100k: Some("CCCCCC"), shade_100k: None, srgb: "8DBD6C", dark_text: true },
            2 => DspFillSpec { scheme: Some("accent3"), tint_100k: None, shade_100k: Some("D9000"), srgb: "5F933C", dark_text: false },
            3 => DspFillSpec { scheme: Some("accent3"), tint_100k: Some("99999"), shade_100k: None, srgb: "A9D18E", dark_text: true },
            4 => DspFillSpec { scheme: Some("accent3"), tint_100k: None, shade_100k: Some("B3000"), srgb: "4E7932", dark_text: false },
            _ => DspFillSpec { scheme: Some("accent3"), tint_100k: Some("66666"), shade_100k: None, srgb: "C5E0B4", dark_text: true },
        },
        SmartArtColorPalette::Monochrome => match slot {
            0 => DspFillSpec { scheme: None, tint_100k: None, shade_100k: None, srgb: "374151", dark_text: false },
            1 => DspFillSpec { scheme: None, tint_100k: None, shade_100k: None, srgb: "4B5563", dark_text: false },
            2 => DspFillSpec { scheme: None, tint_100k: None, shade_100k: None, srgb: "6B7280", dark_text: false },
            3 => DspFillSpec { scheme: None, tint_100k: None, shade_100k: None, srgb: "9CA3AF", dark_text: true },
            4 => DspFillSpec { scheme: None, tint_100k: None, shade_100k: None, srgb: "D1D5DB", dark_text: true },
            _ => DspFillSpec { scheme: None, tint_100k: None, shade_100k: None, srgb: "E5E7EB", dark_text: true },
        },
        SmartArtColorPalette::HighContrast => match slot {
            0 => DspFillSpec { scheme: None, tint_100k: None, shade_100k: None, srgb: "111827", dark_text: false },
            1 => DspFillSpec { scheme: None, tint_100k: None, shade_100k: None, srgb: "1E3A8A", dark_text: false },
            2 => DspFillSpec { scheme: None, tint_100k: None, shade_100k: None, srgb: "0F172A", dark_text: false },
            3 => DspFillSpec { scheme: None, tint_100k: None, shade_100k: None, srgb: "312E81", dark_text: false },
            4 => DspFillSpec { scheme: None, tint_100k: None, shade_100k: None, srgb: "14532D", dark_text: false },
            _ => DspFillSpec { scheme: None, tint_100k: None, shade_100k: None, srgb: "111827", dark_text: false },
        },
    }
}

fn build_dsp_color_node(
    alloc: &mut NodeIdAllocator,
    spec: DspFillSpec,
    alpha_100k: Option<&str>,
) -> OoxmlNode {
    let mut mods = Vec::new();
    if let Some(t) = spec.tint_100k {
        mods.push(OoxmlNode::Element(a_elem(alloc, "tint", vec![unprefixed("val", t)], Vec::new())));
    }
    if let Some(s) = spec.shade_100k {
        mods.push(OoxmlNode::Element(a_elem(alloc, "shade", vec![unprefixed("val", s)], Vec::new())));
    }
    if let Some(a) = alpha_100k {
        mods.push(OoxmlNode::Element(a_elem(alloc, "alpha", vec![unprefixed("val", a)], Vec::new())));
    }
    let (tag, val) = match spec.scheme {
        Some(scheme) => ("schemeClr", scheme),
        None => ("srgbClr", spec.srgb),
    };
    OoxmlNode::Element(a_elem(alloc, tag, vec![unprefixed("val", val)], mods))
}

fn wrap_emu_label_lines(label: &str, box_w_emu: i64, box_h_emu: i64) -> (Vec<String>, i64) {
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

fn format_dsp_node_label(node: &SmartArtNode) -> String {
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

struct DspCanvas {
    alloc: NodeIdAllocator,
    shapes: Vec<OoxmlNode>,
    palette: SmartArtColorPalette,
    seq: u32,
}

#[derive(Clone, Copy)]
struct DspCardStyle<'a> {
    color_idx: usize,
    alpha_100k: Option<&'a str>,
    dashed_stroke: bool,
}

impl DspCanvas {
    fn new(palette: SmartArtColorPalette) -> Self {
        Self {
            alloc: NodeIdAllocator::new(),
            shapes: Vec::new(),
            palette,
            seq: 1,
        }
    }

    fn connector_hex(&self) -> &'static str {
        match self.palette {
            SmartArtColorPalette::HighContrast => "111827",
            SmartArtColorPalette::Monochrome => "374151",
            _ => "4B5563",
        }
    }

    fn stroke_hex(&self, slot_hex: &'static str) -> &'static str {
        match self.palette {
            SmartArtColorPalette::HighContrast => "FACC15",
            SmartArtColorPalette::Monochrome => "1F2937",
            _ => slot_hex,
        }
    }

    fn stroke_width_emu(&self) -> &'static str {
        match self.palette {
            SmartArtColorPalette::HighContrast => "22225",
            _ => "12700",
        }
    }

    fn build_tx_body(&mut self, rect: EmuRect, label: &str, text_hex: &str) -> Arc<OoxmlElement> {
        let (lines, sz) = wrap_emu_label_lines(label, rect.w, rect.h);
        let mut children = vec![
            OoxmlNode::Element(a_elem(
                &mut self.alloc,
                "bodyPr",
                vec![
                    unprefixed("wrap", "square"),
                    unprefixed("anchor", "ctr"),
                    unprefixed("lIns", "38100"),
                    unprefixed("rIns", "38100"),
                    unprefixed("tIns", "19050"),
                    unprefixed("bIns", "19050"),
                ],
                Vec::new(),
            )),
            OoxmlNode::Element(a_elem(&mut self.alloc, "lstStyle", Vec::new(), Vec::new())),
        ];
        if lines.is_empty() {
            let p = a_elem(&mut self.alloc, "p", Vec::new(), Vec::new());
            children.push(OoxmlNode::Element(p));
        } else {
            for line in lines {
                let p_pr = a_elem(
                    &mut self.alloc,
                    "pPr",
                    vec![unprefixed("algn", "ctr")],
                    Vec::new(),
                );
                let clr = a_elem(
                    &mut self.alloc,
                    "srgbClr",
                    vec![unprefixed("val", text_hex)],
                    Vec::new(),
                );
                let fill = a_elem(
                    &mut self.alloc,
                    "solidFill",
                    Vec::new(),
                    vec![OoxmlNode::Element(clr)],
                );
                let latin = a_elem(
                    &mut self.alloc,
                    "latin",
                    vec![unprefixed("typeface", "Calibri")],
                    Vec::new(),
                );
                let r_pr = a_elem(
                    &mut self.alloc,
                    "rPr",
                    vec![
                        unprefixed("lang", "en-US"),
                        unprefixed("sz", sz.to_string()),
                        unprefixed("b", "1"),
                    ],
                    vec![OoxmlNode::Element(fill), OoxmlNode::Element(latin)],
                );
                let t_leaf = Arc::new(OoxmlText {
                    id: self.alloc.alloc(),
                    value: line.into(),
                });
                let t_el = a_elem(
                    &mut self.alloc,
                    "t",
                    Vec::new(),
                    vec![OoxmlNode::Text(t_leaf)],
                );
                let r_el = a_elem(
                    &mut self.alloc,
                    "r",
                    Vec::new(),
                    vec![OoxmlNode::Element(r_pr), OoxmlNode::Element(t_el)],
                );
                let p_el = a_elem(
                    &mut self.alloc,
                    "p",
                    Vec::new(),
                    vec![OoxmlNode::Element(p_pr), OoxmlNode::Element(r_el)],
                );
                children.push(OoxmlNode::Element(p_el));
            }
        }
        dsp_elem(&mut self.alloc, "txBody", Vec::new(), Vec::new(), children)
    }

    fn build_xfrm(&mut self, rect: EmuRect, flip_h: bool, flip_v: bool) -> OoxmlNode {
        let off = a_elem(
            &mut self.alloc,
            "off",
            vec![
                unprefixed("x", rect.x.to_string()),
                unprefixed("y", rect.y.to_string()),
            ],
            Vec::new(),
        );
        let ext = a_elem(
            &mut self.alloc,
            "ext",
            vec![
                unprefixed("cx", rect.w.max(1).to_string()),
                unprefixed("cy", rect.h.max(1).to_string()),
            ],
            Vec::new(),
        );
        let mut attrs = Vec::new();
        if flip_h {
            attrs.push(unprefixed("flipH", "1"));
        }
        if flip_v {
            attrs.push(unprefixed("flipV", "1"));
        }
        OoxmlNode::Element(a_elem(
            &mut self.alloc,
            "xfrm",
            attrs,
            vec![OoxmlNode::Element(off), OoxmlNode::Element(ext)],
        ))
    }

    fn next_nv_sp_pr(&mut self, model_id: &str) -> OoxmlNode {
        self.seq += 1;
        let c_nv_pr = dsp_elem(
            &mut self.alloc,
            "cNvPr",
            vec![
                unprefixed("id", self.seq.to_string()),
                unprefixed("name", format!("Shape {}", self.seq)),
            ],
            Vec::new(),
            Vec::new(),
        );
        let c_nv_sp_pr = dsp_elem(&mut self.alloc, "cNvSpPr", Vec::new(), Vec::new(), Vec::new());
        let _ = model_id;
        OoxmlNode::Element(dsp_elem(
            &mut self.alloc,
            "nvSpPr",
            Vec::new(),
            Vec::new(),
            vec![OoxmlNode::Element(c_nv_pr), OoxmlNode::Element(c_nv_sp_pr)],
        ))
    }

    fn push_card(
        &mut self,
        model_id: &str,
        rect: EmuRect,
        prst: &str,
        color_idx: usize,
        label: &str,
    ) {
        self.push_card_styled(
            model_id,
            rect,
            prst,
            DspCardStyle {
                color_idx,
                alpha_100k: None,
                dashed_stroke: false,
            },
            label,
        );
    }

    fn push_card_styled(
        &mut self,
        model_id: &str,
        rect: EmuRect,
        prst: &str,
        style: DspCardStyle<'_>,
        label: &str,
    ) {
        let fill_spec = palette_fill_spec(self.palette, style.color_idx);
        let xfrm = self.build_xfrm(rect, false, false);
        let av_lst = if prst == "roundRect" {
            let gd = a_elem(
                &mut self.alloc,
                "gd",
                vec![unprefixed("name", "adj"), unprefixed("fmla", "val 10000")],
                Vec::new(),
            );
            a_elem(&mut self.alloc, "avLst", Vec::new(), vec![OoxmlNode::Element(gd)])
        } else {
            a_elem(&mut self.alloc, "avLst", Vec::new(), Vec::new())
        };
        let geom = OoxmlNode::Element(a_elem(
            &mut self.alloc,
            "prstGeom",
            vec![unprefixed("prst", prst)],
            vec![OoxmlNode::Element(av_lst)],
        ));
        let fill_clr = build_dsp_color_node(&mut self.alloc, fill_spec, style.alpha_100k);
        let solid_fill = OoxmlNode::Element(a_elem(
            &mut self.alloc,
            "solidFill",
            Vec::new(),
            vec![fill_clr],
        ));
        let stroke_hex = self.stroke_hex(fill_spec.srgb);
        let stroke_w = self.stroke_width_emu();
        let stroke_clr = OoxmlNode::Element(a_elem(
            &mut self.alloc,
            "srgbClr",
            vec![unprefixed("val", stroke_hex)],
            Vec::new(),
        ));
        let stroke_fill = OoxmlNode::Element(a_elem(
            &mut self.alloc,
            "solidFill",
            Vec::new(),
            vec![stroke_clr],
        ));
        let mut ln_children = vec![stroke_fill];
        if style.dashed_stroke {
            ln_children.push(OoxmlNode::Element(a_elem(
                &mut self.alloc,
                "prstDash",
                vec![unprefixed("val", "dash")],
                Vec::new(),
            )));
        }
        let ln = OoxmlNode::Element(a_elem(
            &mut self.alloc,
            "ln",
            vec![unprefixed("w", stroke_w)],
            ln_children,
        ));
        let sp_pr = OoxmlNode::Element(dsp_elem(
            &mut self.alloc,
            "spPr",
            Vec::new(),
            Vec::new(),
            vec![xfrm, geom, solid_fill, ln],
        ));
        let nv_sp_pr = self.next_nv_sp_pr(model_id);
        let text_hex = if style.alpha_100k.is_some() || fill_spec.dark_text {
            "111827"
        } else {
            "FFFFFF"
        };
        let tx_body = OoxmlNode::Element(self.build_tx_body(rect, label, text_hex));
        let sp = dsp_elem(
            &mut self.alloc,
            "sp",
            vec![unprefixed("modelId", model_id)],
            Vec::new(),
            vec![nv_sp_pr, sp_pr, tx_body],
        );
        self.shapes.push(OoxmlNode::Element(sp));
    }

    fn push_trapezoid(
        &mut self,
        model_id: &str,
        rect: EmuRect,
        top_frac: f64,
        bot_frac: f64,
        color_idx: usize,
        label: &str,
    ) {
        let fill_spec = palette_fill_spec(self.palette, color_idx);
        let xfrm = self.build_xfrm(rect, false, false);
        let top_l = ((0.5 - 0.5 * top_frac) * 10000.0).round() as i64;
        let top_r = ((0.5 + 0.5 * top_frac) * 10000.0).round() as i64;
        let bot_l = ((0.5 - 0.5 * bot_frac) * 10000.0).round() as i64;
        let bot_r = ((0.5 + 0.5 * bot_frac) * 10000.0).round() as i64;

        let mut path_children = Vec::new();
        let pt_node = |alloc: &mut NodeIdAllocator, tag: &str, x: i64, y: i64| {
            let pt = a_elem(
                alloc,
                "pt",
                vec![unprefixed("x", x.to_string()), unprefixed("y", y.to_string())],
                Vec::new(),
            );
            OoxmlNode::Element(a_elem(alloc, tag, Vec::new(), vec![OoxmlNode::Element(pt)]))
        };
        path_children.push(pt_node(&mut self.alloc, "moveTo", top_l, 0));
        if top_r > top_l {
            path_children.push(pt_node(&mut self.alloc, "lnTo", top_r, 0));
        }
        path_children.push(pt_node(&mut self.alloc, "lnTo", bot_r, 10000));
        path_children.push(pt_node(&mut self.alloc, "lnTo", bot_l, 10000));
        path_children.push(OoxmlNode::Element(a_elem(&mut self.alloc, "close", Vec::new(), Vec::new())));

        let path_el = a_elem(
            &mut self.alloc,
            "path",
            vec![unprefixed("w", "10000"), unprefixed("h", "10000")],
            path_children,
        );
        let path_lst = a_elem(
            &mut self.alloc,
            "pathLst",
            Vec::new(),
            vec![OoxmlNode::Element(path_el)],
        );
        let cust_geom = OoxmlNode::Element(a_elem(
            &mut self.alloc,
            "custGeom",
            Vec::new(),
            vec![OoxmlNode::Element(path_lst)],
        ));
        let fill_clr = build_dsp_color_node(&mut self.alloc, fill_spec, None);
        let solid_fill = OoxmlNode::Element(a_elem(
            &mut self.alloc,
            "solidFill",
            Vec::new(),
            vec![fill_clr],
        ));
        let stroke_hex = self.stroke_hex(fill_spec.srgb);
        let stroke_w = self.stroke_width_emu();
        let stroke_clr = OoxmlNode::Element(a_elem(
            &mut self.alloc,
            "srgbClr",
            vec![unprefixed("val", stroke_hex)],
            Vec::new(),
        ));
        let stroke_fill = OoxmlNode::Element(a_elem(
            &mut self.alloc,
            "solidFill",
            Vec::new(),
            vec![stroke_clr],
        ));
        let ln = OoxmlNode::Element(a_elem(
            &mut self.alloc,
            "ln",
            vec![unprefixed("w", stroke_w)],
            vec![stroke_fill],
        ));
        let sp_pr = OoxmlNode::Element(dsp_elem(
            &mut self.alloc,
            "spPr",
            Vec::new(),
            Vec::new(),
            vec![xfrm, cust_geom, solid_fill, ln],
        ));
        let nv_sp_pr = self.next_nv_sp_pr(model_id);
        let text_hex = if fill_spec.dark_text { "111827" } else { "FFFFFF" };
        let tx_body = OoxmlNode::Element(self.build_tx_body(rect, label, text_hex));
        let sp = dsp_elem(
            &mut self.alloc,
            "sp",
            vec![unprefixed("modelId", model_id)],
            Vec::new(),
            vec![nv_sp_pr, sp_pr, tx_body],
        );
        self.shapes.push(OoxmlNode::Element(sp));
    }

    fn push_line(&mut self, p0: (f64, f64), p1: (f64, f64), arrow: bool, width_emu: &str) {
        let (x0, y0) = p0;
        let (x1, y1) = p1;
        if (x1 - x0).hypot(y1 - y0) <= 12_700.0 {
            return;
        }
        let rect = EmuRect::from_bounds(x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1));
        let xfrm = self.build_xfrm(rect, x1 < x0, y1 < y0);
        let av_lst = OoxmlNode::Element(a_elem(&mut self.alloc, "avLst", Vec::new(), Vec::new()));
        let geom = OoxmlNode::Element(a_elem(
            &mut self.alloc,
            "prstGeom",
            vec![unprefixed("prst", "line")],
            vec![av_lst],
        ));
        let no_fill = OoxmlNode::Element(a_elem(&mut self.alloc, "noFill", Vec::new(), Vec::new()));
        let conn_hex = self.connector_hex();
        let clr = OoxmlNode::Element(a_elem(
            &mut self.alloc,
            "srgbClr",
            vec![unprefixed("val", conn_hex)],
            Vec::new(),
        ));
        let sfill = OoxmlNode::Element(a_elem(
            &mut self.alloc,
            "solidFill",
            Vec::new(),
            vec![clr],
        ));
        let mut ln_children = vec![sfill];
        if arrow {
            ln_children.push(OoxmlNode::Element(a_elem(
                &mut self.alloc,
                "tailEnd",
                vec![
                    unprefixed("type", "triangle"),
                    unprefixed("w", "med"),
                    unprefixed("len", "med"),
                ],
                Vec::new(),
            )));
        }
        let ln = OoxmlNode::Element(a_elem(
            &mut self.alloc,
            "ln",
            vec![unprefixed("w", width_emu)],
            ln_children,
        ));
        let sp_pr = OoxmlNode::Element(dsp_elem(
            &mut self.alloc,
            "spPr",
            Vec::new(),
            Vec::new(),
            vec![xfrm, geom, no_fill, ln],
        ));
        let nv_sp_pr = self.next_nv_sp_pr("");
        let sp = dsp_elem(
            &mut self.alloc,
            "sp",
            Vec::new(),
            Vec::new(),
            vec![nv_sp_pr, sp_pr],
        );
        self.shapes.push(OoxmlNode::Element(sp));
    }
}

fn build_dsp_block_list(nodes: &[SmartArtNode], inner: EmuRect, cv: &mut DspCanvas) {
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
    let cell_w = (((inner.w as f64) - gap * ((cols - 1) as f64)) / (cols as f64)).max(4.0 * EMU_PER_PT_F64);
    let cell_h = (((inner.h as f64) - gap * ((rows - 1) as f64)) / (rows as f64)).max(4.0 * EMU_PER_PT_F64);

    for (idx, node) in nodes.iter().enumerate() {
        let r = idx / cols;
        let c = idx % cols;
        let x0 = (inner.x as f64) + (c as f64) * (cell_w + gap);
        let y0 = (inner.y as f64) + (r as f64) * (cell_h + gap);
        let rect = EmuRect::from_bounds(x0, y0, x0 + cell_w, y0 + cell_h);
        cv.push_card(&node.id, rect, "roundRect", idx, &format_dsp_node_label(node));
    }
}

fn build_dsp_process(nodes: &[SmartArtNode], inner: EmuRect, chevron: bool, cv: &mut DspCanvas) {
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
    let box_w = (((inner.w as f64) - gap_x * ((cols - 1) as f64)) / (cols as f64)).max(6.0 * EMU_PER_PT_F64);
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

fn build_dsp_cycle(nodes: &[SmartArtNode], inner: EmuRect, cv: &mut DspCanvas) {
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
        cv.push_card(&nodes[0].id, rect, "roundRect", 0, &format_dsp_node_label(&nodes[0]));
        return;
    }
    let node_w = ((inner.w as f64) * 0.28).clamp(16.0 * EMU_PER_PT_F64, 96.0 * EMU_PER_PT_F64);
    let node_h = ((inner.h as f64) * 0.22).clamp(14.0 * EMU_PER_PT_F64, 48.0 * EMU_PER_PT_F64);
    let rx = (0.5 * (inner.w as f64) - 0.5 * node_w - 4.0 * EMU_PER_PT_F64).max(8.0 * EMU_PER_PT_F64);
    let ry = (0.5 * (inner.h as f64) - 0.5 * node_h - 4.0 * EMU_PER_PT_F64).max(8.0 * EMU_PER_PT_F64);

    let mut rects = Vec::with_capacity(n);
    for i in 0..n {
        let theta = -std::f64::consts::FRAC_PI_2 + (i as f64) * (2.0 * std::f64::consts::PI / (n as f64));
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
        cv.push_card(&node.id, rect, "roundRect", idx, &format_dsp_node_label(node));
    }
}

struct EmuHierNode<'a> {
    node: &'a SmartArtNode,
    depth: usize,
    weight: f64,
    rect: EmuRect,
    assistants: Vec<EmuHierNode<'a>>,
    subordinates: Vec<EmuHierNode<'a>>,
}

fn build_emu_hier_node<'a>(
    node: &'a SmartArtNode,
    depth: usize,
    org_chart: bool,
    max_depth: &mut usize,
) -> EmuHierNode<'a> {
    *max_depth = (*max_depth).max(depth);
    let mut assistants = Vec::new();
    let mut subordinates = Vec::new();
    if depth < MAX_SMARTART_DEPTH {
        for c in &node.children {
            if org_chart && c.role == SmartArtNodeRole::Assistant {
                let mut dummy_depth = depth;
                assistants.push(build_emu_hier_node(c, depth + 1, false, &mut dummy_depth));
            } else {
                subordinates.push(build_emu_hier_node(c, depth + 1, org_chart, max_depth));
            }
        }
    }
    let sub_weight = subordinates.iter().map(|c| c.weight).sum::<f64>();
    let weight = sub_weight.max(if assistants.is_empty() { 1.0 } else { 1.35 });
    EmuHierNode {
        node,
        depth,
        weight,
        rect: EmuRect { x: 0, y: 0, w: 0, h: 0 },
        assistants,
        subordinates,
    }
}

fn assign_emu_hier_rects(
    tree: &mut EmuHierNode<'_>,
    x0: f64,
    span_w: f64,
    inner: EmuRect,
    level_h: f64,
    gap_y: f64,
) {
    let level_idx = tree.depth.saturating_sub(1);
    let y0 = (inner.y as f64) + (level_idx as f64) * (level_h + gap_y);
    let pad = 6.0 * EMU_PER_PT_F64;
    let card_w = (span_w - pad).clamp(10.0 * EMU_PER_PT_F64, span_w.max(10.0 * EMU_PER_PT_F64));
    let cx = x0 + 0.5 * span_w;
    let main_h = if tree.assistants.is_empty() {
        level_h
    } else {
        (level_h * 0.58).max(8.0 * EMU_PER_PT_F64)
    };
    tree.rect = EmuRect::from_bounds(cx - 0.5 * card_w, y0, cx + 0.5 * card_w, y0 + main_h);

    if !tree.assistants.is_empty() {
        let asst_count = tree.assistants.len();
        let asst_y0 = y0 + main_h + gap_y * 0.35;
        let asst_h = (level_h - main_h - gap_y * 0.35).max(8.0 * EMU_PER_PT_F64);
        let asst_w = (span_w * 0.42).clamp(12.0 * EMU_PER_PT_F64, 90.0 * EMU_PER_PT_F64);
        let side_gap = (6.0 * EMU_PER_PT_F64).min(span_w * 0.05);
        for (i, asst) in tree.assistants.iter_mut().enumerate() {
            let ay0 = asst_y0 + (i as f64) * (asst_h / (asst_count as f64));
            let ay1 = ay0 + (asst_h / (asst_count as f64)).max(6.0 * EMU_PER_PT_F64) - 2.0 * EMU_PER_PT_F64;
            let ax0 = (cx + side_gap).min(x0 + span_w - asst_w);
            asst.rect = EmuRect::from_bounds(ax0, ay0, ax0 + asst_w, ay1.max(ay0 + 6.0 * EMU_PER_PT_F64));
        }
    }

    let total_w = tree
        .subordinates
        .iter()
        .map(|c| c.weight)
        .sum::<f64>()
        .max(1.0);
    let mut cursor_x = x0;
    for child in &mut tree.subordinates {
        let child_span = span_w * (child.weight / total_w);
        assign_emu_hier_rects(child, cursor_x, child_span, inner, level_h, gap_y);
        cursor_x += child_span;
    }
}

fn emit_emu_hier_shapes(tree: &EmuHierNode<'_>, cv: &mut DspCanvas) {
    let px = tree.rect.cx();
    let py = (tree.rect.y + tree.rect.h) as f64;
    let sub_top_min = tree
        .subordinates
        .iter()
        .map(|c| c.rect.y as f64)
        .fold(f64::INFINITY, f64::min);
    let asst_bot_max = tree
        .assistants
        .iter()
        .map(|a| (a.rect.y + a.rect.h) as f64)
        .fold(py, f64::max);

    if !tree.assistants.is_empty() {
        let stem_end_y = if tree.subordinates.is_empty() {
            asst_bot_max
        } else {
            0.5 * (asst_bot_max + sub_top_min)
        };
        cv.push_line((px, py), (px, stem_end_y), false, "15875");
        for asst in &tree.assistants {
            let acy = asst.rect.cy();
            cv.push_line((px, acy), (asst.rect.x as f64, acy), false, "15875");
        }
    }
    for child in &tree.subordinates {
        let cx = child.rect.cx();
        let cy = child.rect.y as f64;
        let mid_y = if tree.assistants.is_empty() {
            0.5 * (py + cy)
        } else {
            0.5 * (asst_bot_max.max(py) + cy)
        };
        if tree.assistants.is_empty() {
            cv.push_line((px, py), (px, mid_y), false, "15875");
        }
        cv.push_line((px, mid_y), (cx, mid_y), false, "15875");
        cv.push_line((cx, mid_y), (cx, cy), false, "15875");
        emit_emu_hier_shapes(child, cv);
    }
    for asst in &tree.assistants {
        cv.push_card_styled(
            &asst.node.id,
            asst.rect,
            "roundRect",
            DspCardStyle {
                color_idx: asst.depth.saturating_sub(1),
                alpha_100k: None,
                dashed_stroke: true,
            },
            &asst.node.label,
        );
    }
    cv.push_card(
        &tree.node.id,
        tree.rect,
        "roundRect",
        tree.depth.saturating_sub(1),
        &tree.node.label,
    );
}

fn build_dsp_hierarchy(nodes: &[SmartArtNode], inner: EmuRect, org_chart: bool, cv: &mut DspCanvas) {
    if nodes.is_empty() {
        return;
    }
    let mut max_depth = 1usize;
    let mut forest: Vec<EmuHierNode<'_>> = nodes
        .iter()
        .map(|n| build_emu_hier_node(n, 1, org_chart, &mut max_depth))
        .collect();
    let total_weight: f64 = forest.iter().map(|t| t.weight).sum::<f64>().max(1.0);
    let gap_y = ((inner.h as f64) * 0.06).clamp(8.0 * EMU_PER_PT_F64, 20.0 * EMU_PER_PT_F64);
    let level_h = (((inner.h as f64) - gap_y * ((max_depth - 1) as f64)) / (max_depth as f64))
        .max(10.0 * EMU_PER_PT_F64);

    let mut cursor_x = inner.x as f64;
    for tree in &mut forest {
        let span_w = (inner.w as f64) * (tree.weight / total_weight);
        assign_emu_hier_rects(tree, cursor_x, span_w, inner, level_h, gap_y);
        cursor_x += span_w;
    }
    for tree in &forest {
        emit_emu_hier_shapes(tree, cv);
    }
}

fn build_dsp_matrix(nodes: &[SmartArtNode], inner: EmuRect, cv: &mut DspCanvas) {
    let n = nodes.len();
    if n == 0 {
        return;
    }
    let cols = 2usize;
    let rows = n.div_ceil(cols).max(2);
    let gap = (8.0 * EMU_PER_PT_F64).min((inner.w.min(inner.h) as f64) * 0.08);
    let cell_w = (((inner.w as f64) - gap * ((cols - 1) as f64)) / (cols as f64)).max(6.0 * EMU_PER_PT_F64);
    let cell_h = (((inner.h as f64) - gap * ((rows - 1) as f64)) / (rows as f64)).max(6.0 * EMU_PER_PT_F64);
    cv.push_line((inner.x as f64, inner.cy()), ((inner.x + inner.w) as f64, inner.cy()), false, "9525");
    cv.push_line((inner.cx(), inner.y as f64), (inner.cx(), (inner.y + inner.h) as f64), false, "9525");

    for (idx, node) in nodes.iter().enumerate() {
        let r = idx / cols;
        let c = idx % cols;
        let x0 = (inner.x as f64) + (c as f64) * (cell_w + gap);
        let y0 = (inner.y as f64) + (r as f64) * (cell_h + gap);
        let rect = EmuRect::from_bounds(x0, y0, x0 + cell_w, y0 + cell_h);
        cv.push_card(&node.id, rect, "roundRect", idx, &format_dsp_node_label(node));
    }
}

fn build_dsp_pyramid(nodes: &[SmartArtNode], inner: EmuRect, cv: &mut DspCanvas) {
    let n = nodes.len();
    if n == 0 {
        return;
    }
    let gap_y = ((inner.h as f64) * 0.025).clamp(2.0 * EMU_PER_PT_F64, 6.0 * EMU_PER_PT_F64);
    let band_h = (((inner.h as f64) - gap_y * ((n - 1) as f64)) / (n as f64)).max(4.0 * EMU_PER_PT_F64);
    let cx = inner.cx();
    let half_w = 0.5 * (inner.w as f64);

    for (idx, node) in nodes.iter().enumerate() {
        let top_frac = (idx as f64) / (n as f64);
        let bot_frac = ((idx + 1) as f64) / (n as f64);
        let y0 = (inner.y as f64) + (idx as f64) * (band_h + gap_y);
        let y1 = y0 + band_h;
        let rect = EmuRect::from_bounds(cx - half_w, y0, cx + half_w, y1);
        cv.push_trapezoid(
            &node.id,
            rect,
            top_frac,
            bot_frac,
            idx,
            &format_dsp_node_label(node),
        );
    }
}

fn build_dsp_radial_venn(nodes: &[SmartArtNode], inner: EmuRect, cv: &mut DspCanvas) {
    let n = nodes.len();
    if n == 0 {
        return;
    }
    let cx = inner.cx();
    let cy = inner.cy();
    let min_dim = (inner.w.min(inner.h) as f64).max(16.0 * EMU_PER_PT_F64);
    if n == 1 {
        let d = min_dim * 0.72;
        let rect = EmuRect::from_bounds(cx - 0.5 * d, cy - 0.5 * d, cx + 0.5 * d, cy + 0.5 * d);
        cv.push_card_styled(
            &nodes[0].id,
            rect,
            "ellipse",
            DspCardStyle {
                color_idx: 0,
                alpha_100k: Some("68000"),
                dashed_stroke: false,
            },
            &format_dsp_node_label(&nodes[0]),
        );
        return;
    }
    if n <= 4 {
        let d = min_dim * if n == 2 { 0.58 } else { 0.48 };
        let orbit = d * if n == 2 { 0.34 } else { 0.36 };
        for (idx, node) in nodes.iter().enumerate() {
            let angle = if n == 2 {
                if idx == 0 { std::f64::consts::PI } else { 0.0 }
            } else {
                -std::f64::consts::FRAC_PI_2 + (idx as f64) * (2.0 * std::f64::consts::PI / (n as f64))
            };
            let ncx = cx + orbit * angle.cos();
            let ncy = cy + orbit * angle.sin();
            let rect = EmuRect::from_bounds(ncx - 0.5 * d, ncy - 0.5 * d, ncx + 0.5 * d, ncy + 0.5 * d);
            cv.push_card_styled(
                &node.id,
                rect,
                "ellipse",
                DspCardStyle {
                    color_idx: idx,
                    alpha_100k: Some("68000"),
                    dashed_stroke: false,
                },
                &format_dsp_node_label(node),
            );
        }
        return;
    }
    let center_d = min_dim * 0.36;
    let outer_d = min_dim * 0.30;
    let rx = (0.5 * (inner.w as f64) - 0.5 * outer_d - 4.0 * EMU_PER_PT_F64).max(outer_d * 0.8);
    let ry = (0.5 * (inner.h as f64) - 0.5 * outer_d - 4.0 * EMU_PER_PT_F64).max(outer_d * 0.8);
    let sat_count = n - 1;
    let mut outer_rects = Vec::with_capacity(sat_count);
    for i in 0..sat_count {
        let angle = -std::f64::consts::FRAC_PI_2 + (i as f64) * (2.0 * std::f64::consts::PI / (sat_count as f64));
        let ncx = cx + rx * angle.cos();
        let ncy = cy + ry * angle.sin();
        cv.push_line((cx, cy), (ncx, ncy), false, "15875");
        outer_rects.push(EmuRect::from_bounds(
            ncx - 0.5 * outer_d,
            ncy - 0.5 * outer_d,
            ncx + 0.5 * outer_d,
            ncy + 0.5 * outer_d,
        ));
    }
    for (i, rect) in outer_rects.into_iter().enumerate() {
        let node = &nodes[i + 1];
        cv.push_card_styled(
            &node.id,
            rect,
            "ellipse",
            DspCardStyle {
                color_idx: i + 1,
                alpha_100k: Some("68000"),
                dashed_stroke: false,
            },
            &format_dsp_node_label(node),
        );
    }
    let center_rect = EmuRect::from_bounds(
        cx - 0.5 * center_d,
        cy - 0.5 * center_d,
        cx + 0.5 * center_d,
        cy + 0.5 * center_d,
    );
    cv.push_card(&nodes[0].id, center_rect, "ellipse", 0, &format_dsp_node_label(&nodes[0]));
}

fn build_dsp_picture_accent_list(nodes: &[SmartArtNode], inner: EmuRect, cv: &mut DspCanvas) {
    let n = nodes.len();
    if n == 0 {
        return;
    }
    let cols = if n > 4 && (inner.w as f64) >= (inner.h as f64) * 1.15 {
        2usize
    } else {
        1usize
    };
    let rows = n.div_ceil(cols);
    let gap_x = 10.0 * EMU_PER_PT_F64;
    let gap_y = (8.0 * EMU_PER_PT_F64).min((inner.h as f64) * 0.08);
    let cell_w = (((inner.w as f64) - gap_x * ((cols - 1) as f64)) / (cols as f64)).max(24.0 * EMU_PER_PT_F64);
    let cell_h = (((inner.h as f64) - gap_y * ((rows - 1) as f64)) / (rows as f64)).max(16.0 * EMU_PER_PT_F64);

    for (idx, node) in nodes.iter().enumerate() {
        let r = idx / cols;
        let c = idx % cols;
        let x0 = (inner.x as f64) + (c as f64) * (cell_w + gap_x);
        let y0 = (inner.y as f64) + (r as f64) * (cell_h + gap_y);
        let badge_d = (cell_h * 0.84).min(cell_w * 0.28).max(12.0 * EMU_PER_PT_F64);
        let badge_y = y0 + 0.5 * (cell_h - badge_d);
        let badge_rect = EmuRect::from_bounds(x0, badge_y, x0 + badge_d, badge_y + badge_d);
        let card_x0 = (x0 + badge_d * 0.72).min(x0 + cell_w - 8.0 * EMU_PER_PT_F64);
        let card_rect = EmuRect::from_bounds(card_x0, y0, x0 + cell_w, y0 + cell_h);
        cv.push_card(&node.id, card_rect, "roundRect", idx, &format_dsp_node_label(node));
        cv.push_card(&format!("{}-pic", node.id), badge_rect, "ellipse", idx + 1, "");
    }
}

fn build_dsp_vertical_timeline(nodes: &[SmartArtNode], inner: EmuRect, cv: &mut DspCanvas) {
    let n = nodes.len();
    if n == 0 {
        return;
    }
    let gap_y = (8.0 * EMU_PER_PT_F64).min((inner.h as f64) * 0.06);
    let row_h = (((inner.h as f64) - gap_y * ((n - 1) as f64)) / (n as f64)).max(14.0 * EMU_PER_PT_F64);
    let centered = (inner.w as f64) >= 180.0 * EMU_PER_PT_F64 && n >= 2;
    let spine_x = if centered {
        inner.cx()
    } else {
        (inner.x as f64) + 14.0 * EMU_PER_PT_F64
    };
    let dot_r = (row_h * 0.22).clamp(4.0 * EMU_PER_PT_F64, 9.0 * EMU_PER_PT_F64);
    let first_cy = (inner.y as f64) + 0.5 * row_h;
    let last_cy = (inner.y as f64) + ((n - 1) as f64) * (row_h + gap_y) + 0.5 * row_h;
    if n > 1 {
        cv.push_line((spine_x, first_cy), (spine_x, last_cy), false, "22225");
    }

    let mut dots = Vec::with_capacity(n);
    for (idx, node) in nodes.iter().enumerate() {
        let y0 = (inner.y as f64) + (idx as f64) * (row_h + gap_y);
        let cy = y0 + 0.5 * row_h;
        let conn_gap = dot_r + 12.0 * EMU_PER_PT_F64;
        let card_rect = if centered {
            let half_w = (0.5 * (inner.w as f64) - conn_gap).max(20.0 * EMU_PER_PT_F64);
            if idx % 2 == 0 {
                let cx0 = spine_x + conn_gap;
                cv.push_line((spine_x + dot_r, cy), (cx0, cy), false, "15875");
                EmuRect::from_bounds(cx0, y0, cx0 + half_w, y0 + row_h)
            } else {
                let cx1 = spine_x - conn_gap;
                cv.push_line((spine_x - dot_r, cy), (cx1, cy), false, "15875");
                EmuRect::from_bounds(cx1 - half_w, y0, cx1, y0 + row_h)
            }
        } else {
            let cx0 = spine_x + conn_gap;
            let cx1 = ((inner.x + inner.w) as f64).max(cx0 + 20.0 * EMU_PER_PT_F64);
            cv.push_line((spine_x + dot_r, cy), (cx0, cy), false, "15875");
            EmuRect::from_bounds(cx0, y0, cx1, y0 + row_h)
        };
        cv.push_card(&node.id, card_rect, "roundRect", idx, &format_dsp_node_label(node));
        dots.push((idx, cy));
    }
    for (idx, cy) in dots {
        let dot_rect = EmuRect::from_bounds(spine_x - dot_r, cy - dot_r, spine_x + dot_r, cy + dot_r);
        cv.push_card(&format!("dot-{idx}"), dot_rect, "ellipse", idx, "");
    }
}

/// Builds a canonical `word/diagrams/drawingN.xml` (`<dsp:drawing>`) modeled [`OoxmlPart`]
/// matching `spec` so MS Word and LibreOffice render Rocx-authored SmartArt identically.
#[must_use]
pub(crate) fn build_diagram_drawing_part(part_id: PartId, spec: &SmartArtSpec) -> OoxmlPart {
    let w_emu = spec.width_emu.clamp(1, ST_POSITIVE_COORDINATE_MAX);
    let h_emu = spec.height_emu.clamp(1, ST_POSITIVE_COORDINATE_MAX);
    let pad = ((6.0 * EMU_PER_PT_F64).min(0.1 * (w_emu.min(h_emu) as f64))).round() as i64;
    let inner = EmuRect {
        x: pad,
        y: pad,
        w: (w_emu - 2 * pad).max(1),
        h: (h_emu - 2 * pad).max(1),
    };

    let mut cv = DspCanvas::new(spec.palette);
    match spec.layout {
        SmartArtLayoutKind::BasicBlockList => build_dsp_block_list(&spec.nodes, inner, &mut cv),
        SmartArtLayoutKind::BasicProcess => build_dsp_process(&spec.nodes, inner, false, &mut cv),
        SmartArtLayoutKind::ChevronProcess => build_dsp_process(&spec.nodes, inner, true, &mut cv),
        SmartArtLayoutKind::BasicCycle => build_dsp_cycle(&spec.nodes, inner, &mut cv),
        SmartArtLayoutKind::Hierarchy => build_dsp_hierarchy(&spec.nodes, inner, false, &mut cv),
        SmartArtLayoutKind::OrgChart => build_dsp_hierarchy(&spec.nodes, inner, true, &mut cv),
        SmartArtLayoutKind::BasicMatrix => build_dsp_matrix(&spec.nodes, inner, &mut cv),
        SmartArtLayoutKind::BasicPyramid => build_dsp_pyramid(&spec.nodes, inner, &mut cv),
        SmartArtLayoutKind::RadialVenn => build_dsp_radial_venn(&spec.nodes, inner, &mut cv),
        SmartArtLayoutKind::PictureAccentList => {
            build_dsp_picture_accent_list(&spec.nodes, inner, &mut cv)
        }
        SmartArtLayoutKind::VerticalTimeline => {
            build_dsp_vertical_timeline(&spec.nodes, inner, &mut cv)
        }
    }

    let c_nv_pr = dsp_elem(
        &mut cv.alloc,
        "cNvPr",
        vec![unprefixed("id", "0"), unprefixed("name", "")],
        Vec::new(),
        Vec::new(),
    );
    let c_nv_grp = dsp_elem(&mut cv.alloc, "cNvGrpSpPr", Vec::new(), Vec::new(), Vec::new());
    let nv_grp_sp_pr = OoxmlNode::Element(dsp_elem(
        &mut cv.alloc,
        "nvGrpSpPr",
        Vec::new(),
        Vec::new(),
        vec![OoxmlNode::Element(c_nv_pr), OoxmlNode::Element(c_nv_grp)],
    ));
    let off = a_elem(
        &mut cv.alloc,
        "off",
        vec![unprefixed("x", "0"), unprefixed("y", "0")],
        Vec::new(),
    );
    let ext = a_elem(
        &mut cv.alloc,
        "ext",
        vec![
            unprefixed("cx", w_emu.to_string()),
            unprefixed("cy", h_emu.to_string()),
        ],
        Vec::new(),
    );
    let ch_off = a_elem(
        &mut cv.alloc,
        "chOff",
        vec![unprefixed("x", "0"), unprefixed("y", "0")],
        Vec::new(),
    );
    let ch_ext = a_elem(
        &mut cv.alloc,
        "chExt",
        vec![
            unprefixed("cx", w_emu.to_string()),
            unprefixed("cy", h_emu.to_string()),
        ],
        Vec::new(),
    );
    let xfrm = a_elem(
        &mut cv.alloc,
        "xfrm",
        Vec::new(),
        vec![
            OoxmlNode::Element(off),
            OoxmlNode::Element(ext),
            OoxmlNode::Element(ch_off),
            OoxmlNode::Element(ch_ext),
        ],
    );
    let grp_sp_pr = OoxmlNode::Element(dsp_elem(
        &mut cv.alloc,
        "grpSpPr",
        Vec::new(),
        Vec::new(),
        vec![OoxmlNode::Element(xfrm)],
    ));

    let mut sp_tree_children = vec![nv_grp_sp_pr, grp_sp_pr];
    sp_tree_children.extend(cv.shapes);
    let sp_tree = dsp_elem(
        &mut cv.alloc,
        "spTree",
        Vec::new(),
        Vec::new(),
        sp_tree_children,
    );
    let root = dsp_elem(
        &mut cv.alloc,
        "drawing",
        Vec::new(),
        vec![
            NamespaceBinding {
                prefix: "dsp".to_owned(),
                namespace: XmlNamespace::from_uri(DSP_NS),
            },
            NamespaceBinding {
                prefix: "a".to_owned(),
                namespace: XmlNamespace::DrawingMl,
            },
        ],
        vec![OoxmlNode::Element(sp_tree)],
    );
    OoxmlPart {
        part_id,
        content_type: CONTENT_TYPE_DIAGRAM_DRAWING.to_owned(),
        root,
    }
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

    #[test]
    fn all_eleven_layouts_build_valid_drawing_xml_and_preserve_assistant_roles() {
        let all_layouts = [
            SmartArtLayoutKind::BasicBlockList,
            SmartArtLayoutKind::BasicProcess,
            SmartArtLayoutKind::BasicCycle,
            SmartArtLayoutKind::Hierarchy,
            SmartArtLayoutKind::BasicMatrix,
            SmartArtLayoutKind::BasicPyramid,
            SmartArtLayoutKind::RadialVenn,
            SmartArtLayoutKind::OrgChart,
            SmartArtLayoutKind::ChevronProcess,
            SmartArtLayoutKind::PictureAccentList,
            SmartArtLayoutKind::VerticalTimeline,
        ];
        let nodes = vec![
            SmartArtNode {
                id: "boss".to_owned(),
                label: "Director".to_owned(),
                role: SmartArtNodeRole::Subordinate,
                children: vec![
                    SmartArtNode {
                        id: "ea".to_owned(),
                        label: "Executive Asst".to_owned(),
                        role: SmartArtNodeRole::Assistant,
                        children: Vec::new(),
                    },
                    SmartArtNode {
                        id: "lead".to_owned(),
                        label: "Lead Engineer".to_owned(),
                        role: SmartArtNodeRole::Subordinate,
                        children: Vec::new(),
                    },
                ],
            },
            SmartArtNode {
                id: "ops".to_owned(),
                label: "Operations".to_owned(),
                role: SmartArtNodeRole::Subordinate,
                children: Vec::new(),
            },
            SmartArtNode {
                id: "qa".to_owned(),
                label: "Quality".to_owned(),
                role: SmartArtNodeRole::Subordinate,
                children: Vec::new(),
            },
        ];

        let data_id = PartId::new("word/diagrams/data1.xml").unwrap();
        let draw_id = PartId::new("word/diagrams/drawing1.xml").unwrap();
        for layout in all_layouts {
            let spec = SmartArtSpec {
                layout,
                palette: SmartArtColorPalette::Colorful,
                width_emu: DEFAULT_SMARTART_WIDTH_EMU,
                height_emu: DEFAULT_SMARTART_HEIGHT_EMU,
                nodes: nodes.clone(),
            };
            let data_part = build_diagram_data_part_with_drawing(data_id.clone(), &spec, Some("rId1"));
            assert!(!is_diagram_drawing_invalidated(&data_part));
            let parsed_nodes = parse_diagram_data_part(&data_part);
            assert_eq!(parsed_nodes, nodes);
            assert_eq!(parsed_nodes[0].children[0].role, SmartArtNodeRole::Assistant);

            let layout_part = build_diagram_layout_part(
                PartId::new("word/diagrams/layout1.xml").unwrap(),
                layout,
            );
            assert_eq!(resolve_layout_from_parts(&data_part, Some(&layout_part)), layout);

            let drawing_part = build_diagram_drawing_part(draw_id.clone(), &spec);
            assert_eq!(drawing_part.content_type, CONTENT_TYPE_DIAGRAM_DRAWING);
            let bytes = crate::serialize_ooxml_part(&drawing_part).expect("serialize dsp:drawing");
            let xml = String::from_utf8(bytes).expect("utf8");
            assert!(xml.contains("<dsp:drawing"));
            assert!(xml.contains("<dsp:spTree>"));
            assert!(xml.contains("Director"));
            assert!(xml.contains("Operations"));
        }

        let inv_xml = format!(
            r#"<dgm:dataModel xmlns:dgm="{DGM_NS}" xmlns:dsp="{DSP_NS}"><dgm:extLst><dgm:ext uri="{DSP_NS}"><dsp:dataModelExt relId=""/></dgm:ext></dgm:extLst></dgm:dataModel>"#
        );
        let mut warnings = WarningCollector::new(8);
        let inv_part = build_ooxml_part(
            data_id,
            CONTENT_TYPE_DIAGRAM_DATA,
            &read_xml_bounded(inv_xml.as_bytes(), &ResourceLimits::DEFAULT).unwrap(),
            &mut warnings,
        )
        .unwrap();
        assert!(is_diagram_drawing_invalidated(&inv_part));
    }
}
