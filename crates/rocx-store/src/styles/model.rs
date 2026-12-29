//! Read-only model and inheritance chain resolution for `word/styles.xml`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::errors::StoreRejection;
use crate::namespaces::{ROCX_EXT_NS, XmlNamespace};
use crate::ops::{
    BorderEdgeName, BorderEdgeWrite, OoxmlProperty, TabAlignment, TabLeader, TabStopWrite,
    TableBorderEdge, TableBorderWrite,
};
use crate::package::OoxmlPackage;
use crate::package_edit::styles_part_id;
use crate::tree::{OoxmlElement, OoxmlNode, OoxmlPart};

/// Maximum style inheritance chain depth resolved by [`resolve_style_chain`].
pub const MAX_STYLE_CHAIN_DEPTH: usize = 32;

/// WordprocessingML style category (`ST_StyleType` on `w:style/@w:type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum StyleKind {
    /// Paragraph style (`w:type="paragraph"`).
    #[default]
    Paragraph,
    /// Character run style (`w:type="character"`).
    Character,
    /// Table style (`w:type="table"`).
    Table,
    /// Numbering list style (`w:type="numbering"`).
    Numbering,
}

impl StyleKind {
    /// Returns the OOXML `ST_StyleType` attribute value.
    #[must_use]
    pub const fn as_wml_str(self) -> &'static str {
        match self {
            Self::Paragraph => "paragraph",
            Self::Character => "character",
            Self::Table => "table",
            Self::Numbering => "numbering",
        }
    }

    /// Parses an OOXML `ST_StyleType` attribute string.
    #[must_use]
    pub fn from_wml_str(raw: &str) -> Option<Self> {
        match raw {
            "paragraph" => Some(Self::Paragraph),
            "character" => Some(Self::Character),
            "table" => Some(Self::Table),
            "numbering" => Some(Self::Numbering),
            _ => None,
        }
    }
}

/// Conditional table formatting override region (`ST_TblStyleOverrideType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TableStyleRegion {
    /// Entire table (`wholeTable`).
    WholeTable,
    /// First row (`firstRow`).
    FirstRow,
    /// Last row (`lastRow`).
    LastRow,
    /// First column (`firstCol`).
    FirstCol,
    /// Last column (`lastCol`).
    LastCol,
    /// Odd column banding (`band1Vert`).
    Band1Vert,
    /// Even column banding (`band2Vert`).
    Band2Vert,
    /// Odd row banding (`band1Horz`).
    Band1Horz,
    /// Even row banding (`band2Horz`).
    Band2Horz,
    /// Top-right corner cell (`neCell`).
    NeCell,
    /// Top-left corner cell (`nwCell`).
    NwCell,
    /// Bottom-right corner cell (`seCell`).
    SeCell,
    /// Bottom-left corner cell (`swCell`).
    SwCell,
}

impl TableStyleRegion {
    /// Returns the OOXML `ST_TblStyleOverrideType` token.
    #[must_use]
    pub const fn as_wml_str(self) -> &'static str {
        match self {
            Self::WholeTable => "wholeTable",
            Self::FirstRow => "firstRow",
            Self::LastRow => "lastRow",
            Self::FirstCol => "firstCol",
            Self::LastCol => "lastCol",
            Self::Band1Vert => "band1Vert",
            Self::Band2Vert => "band2Vert",
            Self::Band1Horz => "band1Horz",
            Self::Band2Horz => "band2Horz",
            Self::NeCell => "neCell",
            Self::NwCell => "nwCell",
            Self::SeCell => "seCell",
            Self::SwCell => "swCell",
        }
    }

    /// Parses an OOXML `ST_TblStyleOverrideType` token.
    #[must_use]
    pub fn from_wml_str(raw: &str) -> Option<Self> {
        match raw {
            "wholeTable" => Some(Self::WholeTable),
            "firstRow" => Some(Self::FirstRow),
            "lastRow" => Some(Self::LastRow),
            "firstCol" => Some(Self::FirstCol),
            "lastCol" => Some(Self::LastCol),
            "band1Vert" => Some(Self::Band1Vert),
            "band2Vert" => Some(Self::Band2Vert),
            "band1Horz" => Some(Self::Band1Horz),
            "band2Horz" => Some(Self::Band2Horz),
            "neCell" => Some(Self::NeCell),
            "nwCell" => Some(Self::NwCell),
            "seCell" => Some(Self::SeCell),
            "swCell" => Some(Self::SwCell),
            _ => None,
        }
    }
}

/// Conditional table region formatting parsed from `<w:tblStylePr>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableStyleConditional {
    /// Conditional region selector (`w:type`).
    pub region: TableStyleRegion,
    /// Paragraph properties (`w:pPr`).
    pub p_pr: Vec<OoxmlProperty>,
    /// Run properties (`w:rPr`).
    pub r_pr: Vec<OoxmlProperty>,
    /// Table properties (`w:tblPr`, excluding `w:tblBorders`).
    pub tbl_pr: Vec<OoxmlProperty>,
    /// Table borders (`w:tblPr/w:tblBorders`).
    pub tbl_borders: Vec<TableBorderWrite>,
    /// Row properties (`w:trPr`).
    pub tr_pr: Vec<OoxmlProperty>,
    /// Cell properties (`w:tcPr`, excluding `w:tcBorders`).
    pub tc_pr: Vec<OoxmlProperty>,
    /// Cell borders (`w:tcPr/w:tcBorders`).
    pub tc_borders: Vec<TableBorderWrite>,
}

/// Numbering association attached to a paragraph style (`<w:pPr>/<w:numPr>`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StyleNumPr {
    /// Target numbering instance ID (`<w:numId w:val="..."/>`; `"0"` suppresses inherited numbering).
    pub num_id: String,
    /// Zero-based list level (`<w:ilvl w:val="..."/>`, `0..=8`).
    pub ilvl: u8,
}

/// Validates a `<w:framePr>` [`OoxmlProperty`] against WordprocessingML bounds and enums.
pub fn validate_frame_pr_property(prop: &OoxmlProperty) -> Result<(), StoreRejection> {
    if prop.local_name != "framePr" {
        return Ok(());
    }
    for (k, v) in &prop.attributes {
        match k.as_str() {
            "w" | "h" | "hSpace" | "vSpace" => {
                let n = v.parse::<u32>().map_err(|_| {
                    StoreRejection::InvalidArgs(format!(
                        "invalid non-negative integer for `framePr/@{k}`"
                    ))
                })?;
                if n > 31_680 {
                    return Err(StoreRejection::InvalidArgs(format!(
                        "`framePr/@{k}` ({n}) exceeds 31680 twips"
                    )));
                }
            }
            "x" | "y" => {
                let n = v.parse::<i32>().map_err(|_| {
                    StoreRejection::InvalidArgs(format!(
                        "invalid signed integer for `framePr/@{k}`"
                    ))
                })?;
                if !(-31_680..=31_680).contains(&n) {
                    return Err(StoreRejection::InvalidArgs(format!(
                        "`framePr/@{k}` ({n}) out of range (-31680..=31680)"
                    )));
                }
            }
            "hRule" if !matches!(v.as_str(), "auto" | "atLeast" | "exact") => {
                return Err(StoreRejection::InvalidArgs(format!(
                    "invalid `framePr/@hRule`: `{v}`"
                )));
            }
            "wrap"
                if !matches!(
                    v.as_str(),
                    "auto" | "around" | "notBeside" | "none" | "through" | "tight"
                ) =>
            {
                return Err(StoreRejection::InvalidArgs(format!(
                    "invalid `framePr/@wrap`: `{v}`"
                )));
            }
            "hAnchor" | "vAnchor" if !matches!(v.as_str(), "text" | "margin" | "page") => {
                return Err(StoreRejection::InvalidArgs(format!(
                    "invalid `framePr/@{k}`: `{v}`"
                )));
            }
            "xAlign"
                if !matches!(
                    v.as_str(),
                    "left" | "center" | "right" | "inside" | "outside"
                ) =>
            {
                return Err(StoreRejection::InvalidArgs(format!(
                    "invalid `framePr/@xAlign`: `{v}`"
                )));
            }
            "yAlign"
                if !matches!(
                    v.as_str(),
                    "inline" | "top" | "center" | "bottom" | "inside" | "outside"
                ) =>
            {
                return Err(StoreRejection::InvalidArgs(format!(
                    "invalid `framePr/@yAlign`: `{v}`"
                )));
            }
            "anchorLock" if !matches!(v.as_str(), "0" | "1" | "true" | "false" | "on" | "off") => {
                return Err(StoreRejection::InvalidArgs(format!(
                    "invalid `framePr/@anchorLock`: `{v}`"
                )));
            }
            "dropCap" | "lines" | "hRule" | "wrap" | "hAnchor" | "vAnchor" | "xAlign"
            | "yAlign" | "anchorLock" => {}
            other => {
                return Err(StoreRejection::InvalidArgs(format!(
                    "unsupported `framePr` attribute `{other}`"
                )));
            }
        }
    }
    Ok(())
}

/// Extension properties on a style's run properties.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct StyleTypography {
    /// Word 2010 typography settings.
    pub features: rocx_contracts::OpenTypeFeatureSettings,
    /// Axis tags and decimal coordinates, preserving equality of style definitions.
    pub axes: Vec<([u8; 4], String)>,
}

impl StyleTypography {
    /// Convert stored decimal coordinates for shaping and validation.
    pub fn coordinates(&self) -> Result<Vec<rocx_contracts::FontVariationCoord>, StoreRejection> {
        self.axes
            .iter()
            .map(|(tag, value)| {
                let value = value
                    .parse()
                    .map_err(|_| StoreRejection::InvalidArgs("Invalid axis coordinate".into()))?;
                rocx_contracts::FontVariationCoord::new(*tag, value)
                    .map_err(|e| StoreRejection::InvalidArgs(e.to_string()))
            })
            .collect()
    }
}

/// Read/write representation of one `<w:style>` definition in `word/styles.xml`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct StyleDefinition {
    /// Style category (`paragraph`, `character`, `table`, `numbering`).
    pub kind: StyleKind,
    /// Unique style identifier (`w:styleId`).
    pub style_id: String,
    /// Human-readable display name (`w:name/@w:val`).
    pub name: String,
    /// Whether this style is the default for its category (`w:default="1"`).
    pub is_default: bool,
    /// Whether this style is a user-authored custom style (`w:customStyle="1"`).
    pub is_custom: bool,
    /// Parent style ID (`w:basedOn/@w:val`).
    pub based_on: Option<String>,
    /// Style applied to the following paragraph on Enter (`w:next/@w:val`).
    pub next: Option<String>,
    /// Linked paragraph/character counterpart style ID (`w:link/@w:val`).
    pub link: Option<String>,
    /// Gallery sort priority (`w:uiPriority/@w:val`).
    pub ui_priority: Option<u32>,
    /// Quick Styles gallery flag (`w:qFormat`).
    pub quick_style: bool,
    /// Hidden from primary gallery until used (`w:semiHidden`).
    pub semi_hidden: bool,
    /// Automatically unhidden when applied (`w:unhideWhenUsed`).
    pub unhide_when_used: bool,
    /// Paragraph formatting properties (`w:pPr`, excluding `w:pBdr`).
    pub p_pr: Vec<OoxmlProperty>,
    /// Run formatting properties (`w:rPr`).
    pub r_pr: Vec<OoxmlProperty>,
    /// OpenType and variable font extensions.
    #[serde(default)]
    pub typography: StyleTypography,
    /// Paragraph borders (`w:pPr/w:pBdr`).
    pub p_borders: Vec<BorderEdgeWrite>,
    /// Paragraph tab stops (`w:pPr/w:tabs`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub p_tabs: Vec<TabStopWrite>,
    /// Paragraph numbering link (`w:pPr/w:numPr`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p_num_pr: Option<StyleNumPr>,
    /// Automatic redaction flag stored as `<rocx:redact/>` (`rocx:val="0"` for explicit `false`)
    /// inside `<w:pPr>` on paragraph styles. `None` inherits from `basedOn` (default `false`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redact: Option<bool>,
    /// Table properties (`w:tblPr`, excluding `w:tblBorders`).
    pub tbl_pr: Vec<OoxmlProperty>,
    /// Table borders (`w:tblPr/w:tblBorders`).
    pub tbl_borders: Vec<TableBorderWrite>,
    /// Table row properties (`w:trPr`).
    pub tr_pr: Vec<OoxmlProperty>,
    /// Table cell properties (`w:tcPr`, excluding `w:tcBorders`).
    pub tc_pr: Vec<OoxmlProperty>,
    /// Table cell borders (`w:tcPr/w:tcBorders`).
    pub tc_borders: Vec<TableBorderWrite>,
    /// Conditional table formatting overrides (`w:tblStylePr`).
    pub tbl_style_pr: Vec<TableStyleConditional>,
}

impl StyleDefinition {
    /// Constructs a new custom style definition with defaults for optional fields.
    #[must_use]
    pub fn new(kind: StyleKind, style_id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            kind,
            style_id: style_id.into(),
            name: name.into(),
            is_default: false,
            is_custom: true,
            ..Default::default()
        }
    }
}

/// Returns the active `word/styles.xml` part, if present.
#[must_use]
pub(crate) fn styles_part(pkg: &OoxmlPackage) -> Option<&OoxmlPart> {
    let part_id = styles_part_id(pkg)?;
    pkg.part(&part_id)
}

/// Parses all valid `<w:style>` definitions in `word/styles.xml` in document order.
#[must_use]
pub fn list_styles(pkg: &OoxmlPackage) -> Vec<StyleDefinition> {
    let Some(part) = styles_part(pkg) else {
        return Vec::new();
    };
    part.root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("style"))
        .filter_map(|e| parse_style_element(e))
        .collect()
}

/// Looks up one `<w:style>` definition by `style_id`.
#[must_use]
pub fn get_style(pkg: &OoxmlPackage, style_id: &str) -> Option<StyleDefinition> {
    let part = styles_part(pkg)?;
    part.root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("style") && e.wml_attr("styleId") == Some(style_id))
        .and_then(|e| parse_style_element(e))
}

/// Resolves the `basedOn` inheritance chain starting at `style_id`, guarded against cycles and
/// capped at [`MAX_STYLE_CHAIN_DEPTH`] (`32`).
#[must_use]
pub fn resolve_style_chain(pkg: &OoxmlPackage, style_id: &str) -> Vec<StyleDefinition> {
    let all = list_styles(pkg);
    if all.is_empty() {
        return Vec::new();
    }
    let by_id: HashMap<String, StyleDefinition> = all
        .into_iter()
        .map(|def| (def.style_id.clone(), def))
        .collect();

    let mut chain = Vec::new();
    let mut visited = HashSet::new();
    let mut current = Some(style_id.to_owned());

    while let Some(id) = current {
        if chain.len() >= MAX_STYLE_CHAIN_DEPTH || !visited.insert(id.clone()) {
            break;
        }
        let Some(def) = by_id.get(&id) else {
            break;
        };
        current = def.based_on.clone();
        chain.push(def.clone());
    }
    chain
}

pub(crate) fn wml_on_off_attr(raw: Option<&str>, present_default: bool) -> bool {
    match raw {
        None => present_default,
        Some(v) => !matches!(v, "0" | "false" | "off"),
    }
}

fn wml_child_on_off(style_elem: &OoxmlElement, local: &str) -> bool {
    find_wml_child(style_elem, local).is_some_and(|e| wml_on_off_attr(e.wml_attr("val"), true))
}

fn doc_defaults_ppr_flag(styles_root: &OoxmlElement, local_name: &str) -> Option<bool> {
    let dd = find_wml_child(styles_root, "docDefaults")?;
    let ppr_def = find_wml_child(dd, "pPrDefault")?;
    let ppr = find_wml_child(ppr_def, "pPr")?;
    let el = find_wml_child(ppr, local_name)?;
    Some(wml_on_off_attr(el.wml_attr("val"), true))
}

fn paragraph_style_chain<'a>(
    by_id: &'a BTreeMap<String, StyleDefinition>,
    tip_id: &str,
) -> Vec<&'a StyleDefinition> {
    let mut tip_first = Vec::new();
    let mut visited = BTreeSet::new();
    let mut current = Some(tip_id);
    while let Some(id) = current {
        if tip_first.len() >= MAX_STYLE_CHAIN_DEPTH || !visited.insert(id) {
            break;
        }
        let Some(def) = by_id.get(id) else {
            break;
        };
        tip_first.push(def);
        current = def.based_on.as_deref();
    }
    tip_first.reverse();
    tip_first
}

/// Resolves whether `p_style_id` (or the default paragraph style / `docDefaults`) enables the
/// given boolean `<w:pPr>` flag (`<w:suppressLineNumbers>`, `<w:suppressAutoHyphens>`, etc.).
#[must_use]
pub(crate) fn style_inherited_ppr_flag(
    pkg: &OoxmlPackage,
    p_style_id: Option<&str>,
    local_name: &str,
) -> bool {
    let Some(part) = styles_part(pkg) else {
        return false;
    };
    let mut active = doc_defaults_ppr_flag(&part.root, local_name).unwrap_or(false);
    let mut by_id: BTreeMap<String, StyleDefinition> = BTreeMap::new();
    let mut default_p_style_id: Option<String> = None;
    for def in list_styles(pkg) {
        if def.kind != StyleKind::Paragraph {
            continue;
        }
        if def.is_default {
            default_p_style_id = Some(def.style_id.clone());
        }
        by_id.insert(def.style_id.clone(), def);
    }
    let chain = p_style_id
        .filter(|id| !id.trim().is_empty())
        .map(|id| paragraph_style_chain(&by_id, id))
        .filter(|c| !c.is_empty())
        .or_else(|| {
            default_p_style_id
                .as_deref()
                .map(|id| paragraph_style_chain(&by_id, id))
        })
        .unwrap_or_default();
    for def in chain {
        if let Some(prop) = def.p_pr.iter().rev().find(|p| p.local_name == local_name) {
            active = wml_on_off_attr(prop.attributes.get("val").map(String::as_str), true);
        }
    }
    active
}

pub(crate) fn find_wml_child<'a>(
    elem: &'a OoxmlElement,
    local: &str,
) -> Option<&'a std::sync::Arc<OoxmlElement>> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml(local))
}

fn parse_simple_wml_properties(
    container: Option<&OoxmlElement>,
    skip_children: &[&str],
) -> Vec<OoxmlProperty> {
    let Some(container) = container else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for child in &container.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.namespace != XmlNamespace::Wml || skip_children.contains(&ce.local_name.as_ref()) {
            continue;
        }
        if !ce.children.is_empty() {
            continue;
        }
        let mut attributes = BTreeMap::new();
        for attr in &ce.attributes {
            if attr.namespace == XmlNamespace::Wml || attr.namespace == XmlNamespace::None {
                attributes.insert(
                    attr.local_name.as_ref().to_owned(),
                    attr.value.as_ref().to_owned(),
                );
            }
        }
        out.push(OoxmlProperty {
            local_name: ce.local_name.as_ref().to_owned(),
            attributes,
        });
    }
    out
}

struct ParsedBorderAttrs {
    val: String,
    size_eighths_pt: Option<u32>,
    space_pt: Option<u32>,
    color: Option<String>,
    theme_color: Option<String>,
    theme_tint: Option<String>,
    theme_shade: Option<String>,
    shadow: Option<bool>,
    frame: Option<bool>,
}

fn parse_border_edge_common(edge_elem: &OoxmlElement) -> Option<ParsedBorderAttrs> {
    let val = edge_elem.wml_attr("val")?.to_owned();
    let size_eighths_pt = edge_elem.wml_attr("sz").and_then(|v| v.parse::<u32>().ok());
    let space_pt = edge_elem
        .wml_attr("space")
        .and_then(|v| v.parse::<u32>().ok());
    let color = edge_elem.wml_attr("color").map(str::to_owned);
    let theme_color = edge_elem.wml_attr("themeColor").map(str::to_owned);
    let theme_tint = edge_elem.wml_attr("themeTint").map(str::to_owned);
    let theme_shade = edge_elem.wml_attr("themeShade").map(str::to_owned);
    let shadow = edge_elem
        .wml_attr("shadow")
        .map(|v| !matches!(v, "0" | "false" | "off"));
    let frame = edge_elem
        .wml_attr("frame")
        .map(|v| !matches!(v, "0" | "false" | "off"));
    Some(ParsedBorderAttrs {
        val,
        size_eighths_pt,
        space_pt,
        color,
        theme_color,
        theme_tint,
        theme_shade,
        shadow,
        frame,
    })
}

fn parse_p_borders(ppr: Option<&OoxmlElement>) -> Vec<BorderEdgeWrite> {
    let Some(pbdr) = ppr.and_then(|p| find_wml_child(p, "pBdr")) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for child in &pbdr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.namespace != XmlNamespace::Wml {
            continue;
        }
        let Some(edge) = BorderEdgeName::ALL
            .iter()
            .copied()
            .find(|e| e.as_wml_local() == ce.local_name.as_ref())
        else {
            continue;
        };
        if let Some(parsed) = parse_border_edge_common(ce) {
            out.push(BorderEdgeWrite {
                edge,
                val: parsed.val,
                size_eighths_pt: parsed.size_eighths_pt,
                space_pt: parsed.space_pt,
                color: parsed.color,
                theme_color: parsed.theme_color,
                theme_tint: parsed.theme_tint,
                theme_shade: parsed.theme_shade,
                shadow: parsed.shadow,
                frame: parsed.frame,
            });
        }
    }
    out
}

fn parse_p_tabs(ppr: Option<&OoxmlElement>) -> Vec<TabStopWrite> {
    let Some(tabs) = ppr.and_then(|p| find_wml_child(p, "tabs")) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for child in &tabs.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if !ce.is_wml("tab") {
            continue;
        }
        let Some(alignment) = ce.wml_attr("val").and_then(TabAlignment::from_wml_str) else {
            continue;
        };
        let Some(position_twips) = ce.wml_attr("pos").and_then(|v| v.parse::<i32>().ok()) else {
            continue;
        };
        let leader = ce
            .wml_attr("leader")
            .and_then(TabLeader::from_wml_str)
            .unwrap_or(TabLeader::None);
        out.push(TabStopWrite {
            position_twips,
            alignment,
            leader,
        });
    }
    out
}

fn parse_p_num_pr(ppr: Option<&OoxmlElement>) -> Option<StyleNumPr> {
    let num_pr = ppr.and_then(|p| find_wml_child(p, "numPr"))?;
    let num_id = find_wml_child(num_pr, "numId")
        .and_then(|e| e.wml_attr("val"))?
        .to_owned();
    let ilvl = find_wml_child(num_pr, "ilvl")
        .and_then(|e| e.wml_attr("val"))
        .and_then(|v| v.parse::<u8>().ok())
        .unwrap_or(0)
        .min(8);
    Some(StyleNumPr { num_id, ilvl })
}

/// Reads the optional `<rocx:redact/>` flag from a style's `<w:pPr>` container.
#[must_use]
pub fn read_style_redact_flag(elem: &OoxmlElement) -> Option<bool> {
    let ppr = find_wml_child(elem, "pPr").map(std::sync::Arc::as_ref);
    parse_p_redact(ppr)
}

pub(crate) fn is_rocx_redact_elem(elem: &OoxmlElement) -> bool {
    elem.namespace == XmlNamespace::from_uri(ROCX_EXT_NS) && elem.local_name.as_ref() == "redact"
}

fn parse_p_redact(ppr: Option<&OoxmlElement>) -> Option<bool> {
    let ppr = ppr?;
    let rocx_ns = XmlNamespace::from_uri(ROCX_EXT_NS);
    let elem = ppr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .rev()
        .find(|e| is_rocx_redact_elem(e))?;
    let raw = elem
        .attributes
        .iter()
        .find(|a| {
            a.local_name.as_ref() == "val"
                && (a.namespace == rocx_ns
                    || a.namespace == XmlNamespace::None
                    || a.namespace == XmlNamespace::Wml)
        })
        .map(|a| a.value.as_ref());
    Some(wml_on_off_attr(raw, true))
}

fn parse_table_borders(
    container: Option<&OoxmlElement>,
    borders_local: &str,
) -> Vec<TableBorderWrite> {
    let Some(borders_elem) = container.and_then(|c| find_wml_child(c, borders_local)) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for child in &borders_elem.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.namespace != XmlNamespace::Wml {
            continue;
        }
        let Some(edge) = TableBorderEdge::TC_ORDER
            .iter()
            .copied()
            .find(|e| e.as_wml_local() == ce.local_name.as_ref())
        else {
            continue;
        };
        if let Some(parsed) = parse_border_edge_common(ce) {
            out.push(TableBorderWrite {
                edge,
                val: parsed.val,
                size_eighths_pt: parsed.size_eighths_pt,
                space_pt: parsed.space_pt,
                color: parsed.color,
                theme_color: parsed.theme_color,
                theme_tint: parsed.theme_tint,
                theme_shade: parsed.theme_shade,
                shadow: parsed.shadow,
                frame: parsed.frame,
            });
        }
    }
    out
}

fn parse_tbl_style_pr(elem: &OoxmlElement) -> Option<TableStyleConditional> {
    let region_raw = elem.wml_attr("type")?;
    let region = TableStyleRegion::from_wml_str(region_raw)?;
    let ppr = find_wml_child(elem, "pPr").map(std::sync::Arc::as_ref);
    let rpr = find_wml_child(elem, "rPr").map(std::sync::Arc::as_ref);
    let tbl_pr = find_wml_child(elem, "tblPr").map(std::sync::Arc::as_ref);
    let tr_pr = find_wml_child(elem, "trPr").map(std::sync::Arc::as_ref);
    let tc_pr = find_wml_child(elem, "tcPr").map(std::sync::Arc::as_ref);

    Some(TableStyleConditional {
        region,
        p_pr: parse_simple_wml_properties(ppr, &["pBdr", "tabs", "pPrChange"]),
        r_pr: parse_simple_wml_properties(rpr, &["rPrChange"]),
        tbl_pr: parse_simple_wml_properties(tbl_pr, &["tblBorders", "tblPrChange"]),
        tbl_borders: parse_table_borders(tbl_pr, "tblBorders"),
        tr_pr: parse_simple_wml_properties(tr_pr, &["trPrChange"]),
        tc_pr: parse_simple_wml_properties(tc_pr, &["tcBorders", "tcPrChange"]),
        tc_borders: parse_table_borders(tc_pr, "tcBorders"),
    })
}

pub(crate) fn parse_style_element(elem: &OoxmlElement) -> Option<StyleDefinition> {
    let style_id = elem.wml_attr("styleId")?.to_owned();
    let kind = elem
        .wml_attr("type")
        .map_or(Some(StyleKind::Paragraph), StyleKind::from_wml_str)?;
    let is_default = wml_on_off_attr(elem.wml_attr("default"), false);
    let is_custom = wml_on_off_attr(elem.wml_attr("customStyle"), false);
    let name = find_wml_child(elem, "name")
        .and_then(|e| e.wml_attr("val"))
        .unwrap_or(&style_id)
        .to_owned();
    let based_on = find_wml_child(elem, "basedOn")
        .and_then(|e| e.wml_attr("val"))
        .map(str::to_owned);
    let next = find_wml_child(elem, "next")
        .and_then(|e| e.wml_attr("val"))
        .map(str::to_owned);
    let link = find_wml_child(elem, "link")
        .and_then(|e| e.wml_attr("val"))
        .map(str::to_owned);
    let ui_priority = find_wml_child(elem, "uiPriority")
        .and_then(|e| e.wml_attr("val"))
        .and_then(|v| v.parse::<u32>().ok());

    let ppr = find_wml_child(elem, "pPr").map(std::sync::Arc::as_ref);
    let rpr = find_wml_child(elem, "rPr").map(std::sync::Arc::as_ref);
    let tbl_pr = find_wml_child(elem, "tblPr").map(std::sync::Arc::as_ref);
    let tr_pr = find_wml_child(elem, "trPr").map(std::sync::Arc::as_ref);
    let tc_pr = find_wml_child(elem, "tcPr").map(std::sync::Arc::as_ref);

    let tbl_style_pr = elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("tblStylePr"))
        .filter_map(|e| parse_tbl_style_pr(e))
        .collect();

    Some(StyleDefinition {
        kind,
        style_id,
        name,
        is_default,
        is_custom,
        based_on,
        next,
        link,
        ui_priority,
        quick_style: wml_child_on_off(elem, "qFormat"),
        semi_hidden: wml_child_on_off(elem, "semiHidden"),
        unhide_when_used: wml_child_on_off(elem, "unhideWhenUsed"),
        p_pr: parse_simple_wml_properties(ppr, &["pBdr", "tabs", "numPr", "pPrChange"]),
        typography: rpr
            .map(|r| StyleTypography {
                features: crate::read_rpr_opentype(r),
                axes: crate::read_rpr_variations(r)
                    .into_iter()
                    .map(|c| (c.tag, c.value.to_string()))
                    .collect(),
            })
            .unwrap_or_default(),
        r_pr: parse_simple_wml_properties(rpr, &["rPrChange"]),
        p_borders: parse_p_borders(ppr),
        p_tabs: parse_p_tabs(ppr),
        p_num_pr: parse_p_num_pr(ppr),
        redact: parse_p_redact(ppr),
        tbl_pr: parse_simple_wml_properties(tbl_pr, &["tblBorders", "tblPrChange"]),
        tbl_borders: parse_table_borders(tbl_pr, "tblBorders"),
        tr_pr: parse_simple_wml_properties(tr_pr, &["trPrChange"]),
        tc_pr: parse_simple_wml_properties(tc_pr, &["tcBorders", "tcPrChange"]),
        tc_borders: parse_table_borders(tc_pr, "tcBorders"),
        tbl_style_pr,
    })
}

/// One `<w:lsdException>` override inside `<w:latentStyles>`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct LatentStyleException {
    /// Latent style display name (`w:name`).
    pub name: String,
    /// Optional lock state (`w:locked`).
    pub locked: Option<bool>,
    /// Optional gallery priority (`w:uiPriority`).
    pub ui_priority: Option<u32>,
    /// Optional semi-hidden flag (`w:semiHidden`).
    pub semi_hidden: Option<bool>,
    /// Optional unhide-when-used flag (`w:unhideWhenUsed`).
    pub unhide_when_used: Option<bool>,
    /// Optional quick-style gallery flag (`w:qFormat`).
    pub q_format: Option<bool>,
}

/// Document `<w:latentStyles>` defaults and exceptions inside `word/styles.xml`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LatentStylesSpec {
    /// Default locked state (`w:defLockedState`).
    pub def_locked_state: Option<bool>,
    /// Default gallery priority (`w:defUIPriority`).
    pub def_ui_priority: Option<u32>,
    /// Default semi-hidden flag (`w:defSemiHidden`).
    pub def_semi_hidden: Option<bool>,
    /// Default unhide-when-used flag (`w:defUnhideWhenUsed`).
    pub def_unhide_when_used: Option<bool>,
    /// Default quick-style flag (`w:defQFormat`).
    pub def_q_format: Option<bool>,
    /// Latent style count hint (`w:count`).
    pub count: Option<u32>,
    /// Per-style latent exceptions (`<w:lsdException>`).
    pub exceptions: Vec<LatentStyleException>,
}

fn parse_opt_wml_bool_attr(elem: &OoxmlElement, attr: &str) -> Option<bool> {
    elem.wml_attr(attr)
        .map(|v| matches!(v.trim(), "1" | "true" | "on"))
}

fn parse_opt_wml_u32_attr(elem: &OoxmlElement, attr: &str) -> Option<u32> {
    elem.wml_attr(attr)
        .and_then(|v| v.trim().parse::<u32>().ok())
}

/// Reads `<w:latentStyles>` from `word/styles.xml`, if present.
#[must_use]
pub fn read_latent_styles(pkg: &OoxmlPackage) -> Option<LatentStylesSpec> {
    let part = styles_part(pkg)?;
    let ls = find_wml_child(&part.root, "latentStyles")?;
    let exceptions = ls
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("lsdException"))
        .filter_map(|e| {
            let name = e.wml_attr("name")?.to_owned();
            Some(LatentStyleException {
                name,
                locked: parse_opt_wml_bool_attr(e, "locked"),
                ui_priority: parse_opt_wml_u32_attr(e, "uiPriority"),
                semi_hidden: parse_opt_wml_bool_attr(e, "semiHidden"),
                unhide_when_used: parse_opt_wml_bool_attr(e, "unhideWhenUsed"),
                q_format: parse_opt_wml_bool_attr(e, "qFormat"),
            })
        })
        .collect();
    Some(LatentStylesSpec {
        def_locked_state: parse_opt_wml_bool_attr(ls, "defLockedState"),
        def_ui_priority: parse_opt_wml_u32_attr(ls, "defUIPriority"),
        def_semi_hidden: parse_opt_wml_bool_attr(ls, "defSemiHidden"),
        def_unhide_when_used: parse_opt_wml_bool_attr(ls, "defUnhideWhenUsed"),
        def_q_format: parse_opt_wml_bool_attr(ls, "defQFormat"),
        count: parse_opt_wml_u32_attr(ls, "count"),
        exceptions,
    })
}
