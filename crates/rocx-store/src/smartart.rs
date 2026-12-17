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

mod trapezoid;

mod diagram_colors_part;
use self::diagram_colors_part::{
    a_elem, build_smartart_subtree, dgm_ns, dsp_elem, extract_pt_label, find_dgm_child,
    is_dgm_elem, unprefixed,
};
pub(crate) use self::diagram_colors_part::{
    build_diagram_colors_part, build_diagram_data_part_with_drawing, build_diagram_layout_part,
    build_diagram_quick_style_part, validate_smartart_spec,
};

mod diagram_points;
use self::diagram_points::{
    build_dsp_block_list, build_dsp_color_node, build_dsp_cycle, build_dsp_process,
    format_dsp_node_label, palette_fill_spec, resolve_layout_from_parts,
    resolve_palette_from_parts, resolve_rel_part, wrap_emu_label_lines,
};
pub(crate) use self::diagram_points::{data_model_ext_rel_id, find_dgm_rel_ids};
pub use self::diagram_points::{
    find_diagram_data_part, find_diagram_drawing_part, is_diagram_drawing_invalidated,
    parse_diagram_data_element, parse_diagram_data_part, parse_diagram_data_xml_str,
};

mod dsp;
pub(crate) use self::dsp::build_diagram_drawing_part;
pub use self::dsp::read_smartart_spec;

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

type AdjMap = BTreeMap<String, Vec<(i64, usize, String)>>;

struct ParsedDataPoints {
    doc_ids: BTreeSet<String>,
    pt_order: Vec<String>,
    points: BTreeMap<String, (String, SmartArtNodeRole)>,
    doc_lo_type: Option<String>,
    doc_lo_cat: Option<String>,
    doc_cs_type: Option<String>,
    doc_cs_cat: Option<String>,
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

struct EmuHierNode<'a> {
    node: &'a SmartArtNode,
    depth: usize,
    weight: f64,
    rect: EmuRect,
    assistants: Vec<EmuHierNode<'a>>,
    subordinates: Vec<EmuHierNode<'a>>,
}

#[cfg(test)]
mod tests;
