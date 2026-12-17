//! Mutating style operations and template style import for `word/styles.xml`.

use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::Arc;

use rocx_contracts::{NodeId, PartId};
use serde::{Deserialize, Serialize};

use crate::customizations::{remove_style_shortcut, rename_style_shortcut, upsert_style_shortcut};
use crate::errors::{StoreError, StoreRejection};
use crate::namespaces::{PrefixTag, XmlNamespace};
use crate::opc_names::rels_part_for;
use crate::ops::formatting::{
    build_num_pr, build_paragraph_borders_container, build_tabs_container, sort_property_children,
    validate_paragraph_borders, validate_tab_stops,
};
use crate::ops::section::{remove_wml_attr, upsert_wml_attr};
use crate::ops::table::{build_borders_container, normalize_hex_fill, validate_table_borders};
use crate::ops::{
    BorderEdgeWrite, OoxmlProperty, TabStopWrite, TableBorderEdge, TableBorderWrite,
    TableCellVerticalAlignment, WmlBuilder, subtree_has_revision_markup, validate_ncname,
    validate_non_empty_xml,
};
use crate::package::OoxmlPackage;
use crate::package_edit::{adapt_wml_subtree, ensure_part, ensure_styles_part, styles_part_id};
use crate::styles::model::{
    LatentStyleException, LatentStylesSpec, StyleDefinition, StyleKind, StyleNumPr,
    TableStyleConditional, TableStyleRegion, find_wml_child, read_latent_styles, styles_part,
    validate_frame_pr_property,
};
use crate::tree::{
    ElementMeta, NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPart,
};
use crate::xml_util::is_valid_xml_text;

const MAX_CYCLE_CHECK_STEPS: usize = 4_096;

/// Partial patch applied to an existing `<w:style>` definition via [`StyleOp::ModifyStyle`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct StylePatch {
    /// Optional replacement display name (`<w:name w:val="..."/>`).
    pub name: Option<String>,
    /// `None` keeps existing; `Some(None)` clears `<w:basedOn>`; `Some(Some(id))` sets it.
    pub based_on: Option<Option<String>>,
    /// `None` keeps existing; `Some(None)` clears `<w:next>`; `Some(Some(id))` sets it.
    pub next: Option<Option<String>>,
    /// `None` keeps existing; `Some(None)` clears `<w:link>`; `Some(Some(id))` sets it.
    pub link: Option<Option<String>>,
    /// `None` keeps existing; `Some(None)` clears `<w:uiPriority>`; `Some(Some(p))` sets it.
    pub ui_priority: Option<Option<u32>>,
    /// `None` keeps existing; `Some(true)` writes `<w:qFormat/>`; `Some(false)` removes it.
    pub quick_style: Option<bool>,
    /// `None` keeps existing; `Some(true)` writes `<w:semiHidden/>`; `Some(false)` removes it.
    pub semi_hidden: Option<bool>,
    /// `None` keeps existing; `Some(true)` writes `<w:unhideWhenUsed/>`; `Some(false)` removes it.
    pub unhide_when_used: Option<bool>,
    /// `None` keeps existing `<w:pPr>`; `Some(props)` replaces simple paragraph properties.
    pub p_pr: Option<Vec<OoxmlProperty>>,
    /// `None` keeps existing `<w:rPr>`; `Some(props)` replaces simple run properties.
    pub r_pr: Option<Vec<OoxmlProperty>>,
    /// `None` keeps existing `<w:pBdr>`; `Some(edges)` replaces it (empty removes `<w:pBdr>`).
    pub p_borders: Option<Vec<BorderEdgeWrite>>,
    /// `None` keeps existing `<w:tabs>`; `Some(stops)` replaces it (empty removes `<w:tabs>`).
    pub p_tabs: Option<Vec<TabStopWrite>>,
    /// `None` keeps existing `<w:numPr>`; `Some(None)` removes it; `Some(Some(n))` replaces it.
    pub p_num_pr: Option<Option<StyleNumPr>>,
}

/// Partial patch applied to a table style (`w:type="table"`) or conditional `<w:tblStylePr>`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TableStylePatch {
    /// Target conditional region (`None` edits base style properties; `Some(r)` edits `<w:tblStylePr w:type="...">`).
    pub region: Option<TableStyleRegion>,
    /// Removes the matching `<w:tblStylePr>` region when `true` and `region.is_some()`.
    pub remove_region: bool,
    /// Optional `w:tblStyleRowBandSize` count on base `<w:tblPr>`.
    pub row_band_size: Option<Option<u32>>,
    /// Optional `w:tblStyleColBandSize` count on base `<w:tblPr>`.
    pub col_band_size: Option<Option<u32>>,
    /// Optional `<w:tblPr>/<w:tblBorders>` replacement (empty removes `<w:tblBorders>`).
    pub tbl_borders: Option<Vec<TableBorderWrite>>,
    /// Optional `<w:tcPr>/<w:tcBorders>` replacement (empty removes `<w:tcBorders>`).
    pub tc_borders: Option<Vec<TableBorderWrite>>,
    /// Optional `<w:tcPr>/<w:shd w:fill="..."/>` (`Some(None)` clears, `Some(Some(hex))` sets).
    pub cell_fill_hex: Option<Option<String>>,
    /// Optional `<w:tblPr>/<w:shd w:fill="..."/>` (`Some(None)` clears, `Some(Some(hex))` sets).
    pub tbl_fill_hex: Option<Option<String>>,
    /// Optional `<w:tcPr>/<w:vAlign>` (`Some(None)` clears, `Some(Some(align))` sets).
    pub cell_vertical_align: Option<Option<TableCellVerticalAlignment>>,
    /// Optional `<w:pPr>` simple property replacement.
    pub p_pr: Option<Vec<OoxmlProperty>>,
    /// Optional `<w:rPr>` simple property replacement.
    pub r_pr: Option<Vec<OoxmlProperty>>,
    /// Optional `<w:tblPr>` simple property replacement.
    pub tbl_pr: Option<Vec<OoxmlProperty>>,
    /// Optional `<w:trPr>` simple property replacement.
    pub tr_pr: Option<Vec<OoxmlProperty>>,
    /// Optional `<w:tcPr>` simple property replacement.
    pub tc_pr: Option<Vec<OoxmlProperty>>,
}

/// Declarative style authoring operation applied via `TreePackageStore::apply_style_op`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StyleOp {
    /// Creates a new `<w:style>` definition in `word/styles.xml`.
    CreateStyle(StyleDefinition),
    /// Updates metadata and formatting properties on an existing style.
    ModifyStyle {
        /// Existing `w:styleId` to modify.
        style_id: String,
        /// Partial patch applied to the style definition.
        patch: StylePatch,
    },
    /// Removes a non-default custom style, re-parenting child `basedOn` and clearing dangling links.
    DeleteStyle {
        /// Existing `w:styleId` to remove.
        style_id: String,
    },
    /// Renames a style's display name (`<w:name>`) and optionally re-keys its `styleId` package-wide.
    RenameStyle {
        /// Existing `w:styleId`.
        style_id: String,
        /// Replacement `<w:name w:val="..."/>`.
        new_name: String,
        /// Optional replacement `w:styleId` propagated across `styles.xml`, stories, and `numbering.xml`.
        new_style_id: Option<String>,
    },
    /// Modifies base or conditional `<w:tblStylePr>` formatting on a `table` style.
    ModifyTableStyle {
        /// Existing `w:type="table"` style ID.
        style_id: String,
        /// Table style patch.
        patch: TableStylePatch,
    },
    /// Imports styles (with transitive dependencies) and optionally `w:docDefaults` from a template package.
    ImportStylesFromTemplate {
        /// Source `.docx` or `.dotx` package providing style definitions.
        source: OoxmlPackage,
        /// Explicit style IDs to import (or `None` to import all styles from `source`).
        style_ids: Option<Vec<String>>,
        /// When `true`, copies `w:docDefaults` from `source`.
        include_doc_defaults: bool,
        /// When `true`, overwrites matching existing style IDs in target; when `false`, skips them.
        overwrite_existing: bool,
    },
    /// Updates `<w:docDefaults><w:rPrDefault><w:rPr><w:lang .../>` in `word/styles.xml`.
    SetDocDefaultsLanguage {
        /// `None` keeps existing `w:val`; `Some(None)` removes it; `Some(Some(v))` sets it.
        lang: Option<Option<String>>,
        /// `None` keeps existing `w:eastAsia`; `Some(None)` removes it; `Some(Some(v))` sets it.
        east_asia: Option<Option<String>>,
        /// `None` keeps existing `w:bidi`; `Some(None)` removes it; `Some(Some(v))` sets it.
        bidi: Option<Option<String>>,
    },
    /// Sets or clears a document-specific style keyboard shortcut in `word/customizations.xml`.
    SetStyleShortcut {
        /// Target `w:styleId` in `word/styles.xml`.
        style_id: String,
        /// `Some(kcm)` binds shortcut; `None` removes any shortcut for `style_id`.
        kcm_primary: Option<u16>,
    },
    /// Replaces `<w:latentStyles>` defaults and `<w:lsdException>` entries in `word/styles.xml`.
    SetLatentStyles(LatentStylesSpec),
    /// Inserts or updates a single `<w:lsdException>` entry inside `<w:latentStyles>`.
    UpsertLatentStyleException(LatentStyleException),
}

/// Summary returned by [`import_styles_from_template`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StyleImportReport {
    /// Style IDs written or overwritten in the target package.
    pub imported_style_ids: Vec<String>,
    /// Existing target style IDs skipped because `overwrite_existing` was `false`.
    pub skipped_style_ids: Vec<String>,
    /// `true` when `w:docDefaults` was copied/updated from `source`.
    pub imported_doc_defaults: bool,
    /// Package parts created or modified during import.
    pub touched_parts: Vec<PartId>,
}

#[derive(Debug, Clone)]
pub(crate) struct StyleOpSummary {
    pub dirty_nodes: Vec<NodeId>,
    pub created_nodes: Vec<NodeId>,
    pub deleted_nodes: Vec<NodeId>,
    pub touched_parts: Vec<PartId>,
}

fn map_store_err(err: StoreError) -> StoreRejection {
    match err {
        StoreError::TreeInvariant { code, .. } => StoreRejection::TreeInvariant(code),
        StoreError::PackageInvariant { code, .. } => StoreRejection::PackageInvariant(code),
        other => StoreRejection::InvalidOperation(other.to_string()),
    }
}

fn push_unique_part(list: &mut Vec<PartId>, part_id: PartId) {
    if !list.contains(&part_id) {
        list.push(part_id);
    }
}

fn validate_simple_properties(props: &[OoxmlProperty], label: &str) -> Result<(), StoreRejection> {
    let mut seen = HashSet::with_capacity(props.len());
    for prop in props {
        validate_ncname(label, &prop.local_name)?;
        if !seen.insert(prop.local_name.as_str()) {
            return Err(StoreRejection::InvalidArgs(format!(
                "duplicate property `{}` in {label}",
                prop.local_name
            )));
        }
        for (k, v) in &prop.attributes {
            validate_ncname("property attribute", k)?;
            if !is_valid_xml_text(v) {
                return Err(StoreRejection::InvalidArgs(format!(
                    "property attribute `{k}` contains invalid XML text"
                )));
            }
        }
    }
    Ok(())
}

fn validate_conditional_spec(cond: &TableStyleConditional) -> Result<(), StoreRejection> {
    validate_simple_properties(&cond.p_pr, "tblStylePr.pPr")?;
    validate_simple_properties(&cond.r_pr, "tblStylePr.rPr")?;
    validate_simple_properties(&cond.tbl_pr, "tblStylePr.tblPr")?;
    validate_simple_properties(&cond.tr_pr, "tblStylePr.trPr")?;
    validate_simple_properties(&cond.tc_pr, "tblStylePr.tcPr")?;
    validate_table_borders(&cond.tbl_borders, false)?;
    validate_table_borders(&cond.tc_borders, true)?;
    Ok(())
}

fn validate_style_definition(def: &StyleDefinition) -> Result<(), StoreRejection> {
    validate_non_empty_xml("style_id", &def.style_id)?;
    validate_non_empty_xml("style name", &def.name)?;
    if let Some(base) = &def.based_on {
        validate_non_empty_xml("based_on", base)?;
        if base == &def.style_id {
            return Err(StoreRejection::CircularStyleBase);
        }
    }
    if let Some(next) = &def.next {
        validate_non_empty_xml("next", next)?;
    }
    if let Some(link) = &def.link {
        validate_non_empty_xml("link", link)?;
    }
    validate_simple_properties(&def.p_pr, "pPr")?;
    for prop in &def.p_pr {
        validate_frame_pr_property(prop)?;
    }
    validate_simple_properties(&def.r_pr, "rPr")?;
    validate_paragraph_borders(&def.p_borders)?;
    validate_tab_stops(&def.p_tabs)?;
    if let Some(ref num_pr) = def.p_num_pr {
        validate_style_num_pr(num_pr)?;
    }
    validate_simple_properties(&def.tbl_pr, "tblPr")?;
    validate_table_borders(&def.tbl_borders, false)?;
    validate_simple_properties(&def.tr_pr, "trPr")?;
    validate_simple_properties(&def.tc_pr, "tcPr")?;
    validate_table_borders(&def.tc_borders, true)?;
    for cond in &def.tbl_style_pr {
        validate_conditional_spec(cond)?;
    }
    Ok(())
}

fn build_simple_prop_elem(
    prop: &OoxmlProperty,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let attrs: Vec<OoxmlAttribute> = prop
        .attributes
        .iter()
        .map(|(k, v)| builder.attr(k, v.as_str()))
        .collect();
    builder.generic_wml(alloc.alloc(), &prop.local_name, attrs, Vec::new())
}

fn container_node_kind(container_local: &str) -> NodeKind {
    match container_local {
        "pPr" => NodeKind::ParagraphProperties,
        "rPr" => NodeKind::RunProperties,
        "tblPr" => NodeKind::TableProperties,
        _ => NodeKind::Generic,
    }
}

fn is_preserved_complex_child(elem: &OoxmlElement, managed_complex: &[&str]) -> bool {
    if elem.namespace != XmlNamespace::Wml {
        return true;
    }
    if managed_complex.contains(&elem.local_name.as_ref()) {
        return false;
    }
    !elem.children.is_empty()
        || matches!(
            elem.local_name.as_ref(),
            "pPrChange" | "rPrChange" | "tblPrChange" | "trPrChange" | "tcPrChange" | "sectPr"
        )
}

fn update_simple_container(
    container_local: &str,
    prior: Option<&Arc<OoxmlElement>>,
    desired: Option<&[OoxmlProperty]>,
    managed_complex: &[&str],
    extra_complex: Vec<OoxmlNode>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Option<Arc<OoxmlElement>> {
    let mut children = Vec::new();
    if let Some(prev) = prior {
        for child in &prev.children {
            let Some(ce) = child.as_element() else {
                children.push(child.clone());
                continue;
            };
            if desired.is_none() {
                if ce.namespace != XmlNamespace::Wml
                    || !managed_complex.contains(&ce.local_name.as_ref())
                {
                    children.push(child.clone());
                }
            } else if is_preserved_complex_child(ce, managed_complex) {
                children.push(child.clone());
            }
        }
    }
    if let Some(props) = desired {
        for prop in props {
            children.push(OoxmlNode::Element(build_simple_prop_elem(
                prop, builder, alloc,
            )));
        }
    }
    children.extend(extra_complex);
    if children.is_empty() {
        return None;
    }
    let sorted = sort_property_children(container_local, children);
    Some(match prior {
        Some(prev) => prev.with_children(sorted),
        None => builder.elem(
            alloc.alloc(),
            container_node_kind(container_local),
            container_local,
            Vec::new(),
            sorted,
        ),
    })
}

fn set_or_clear_wml_val_child(
    children: &mut Vec<OoxmlNode>,
    local: &str,
    value: Option<&str>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    children.retain(|n| n.as_element().is_none_or(|e| !e.is_wml(local)));
    if let Some(v) = value {
        children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            local,
            vec![builder.attr("val", v)],
            Vec::new(),
        )));
    }
}

fn set_or_clear_wml_flag_child(
    children: &mut Vec<OoxmlNode>,
    local: &str,
    enabled: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    children.retain(|n| n.as_element().is_none_or(|e| !e.is_wml(local)));
    if enabled {
        children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            local,
            Vec::new(),
            Vec::new(),
        )));
    }
}

fn set_or_clear_shd_child(
    children: &mut Vec<OoxmlNode>,
    existing_shd: Option<&Arc<OoxmlElement>>,
    fill_hex: &Option<String>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    children.retain(|n| n.as_element().is_none_or(|e| !e.is_wml("shd")));
    let Some(fill) = fill_hex else {
        return;
    };
    let shd = match existing_shd {
        Some(prev) => {
            let mut attrs = upsert_wml_attr(&prev.attributes, "fill", fill.clone(), builder);
            if prev.wml_attr("val").is_none() {
                attrs = upsert_wml_attr(&attrs, "val", "clear".to_owned(), builder);
            }
            if prev.wml_attr("color").is_none() {
                attrs = upsert_wml_attr(&attrs, "color", "auto".to_owned(), builder);
            }
            builder.with_updated_attrs(prev, attrs, Some(alloc.alloc()))
        }
        None => builder.generic_wml(
            alloc.alloc(),
            "shd",
            vec![
                builder.attr("val", "clear"),
                builder.attr("color", "auto"),
                builder.attr("fill", fill.as_str()),
            ],
            Vec::new(),
        ),
    };
    children.push(OoxmlNode::Element(shd));
}

fn build_style_element_from_def(
    def: &StyleDefinition,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut attrs = vec![
        builder.attr("type", def.kind.as_wml_str()),
        builder.attr("styleId", def.style_id.as_str()),
    ];
    if def.is_default {
        attrs.push(builder.attr("default", "1"));
    }
    if def.is_custom {
        attrs.push(builder.attr("customStyle", "1"));
    }

    let mut children = Vec::new();
    set_or_clear_wml_val_child(
        &mut children,
        "name",
        Some(def.name.as_str()),
        builder,
        alloc,
    );
    if let Some(base) = &def.based_on {
        set_or_clear_wml_val_child(
            &mut children,
            "basedOn",
            Some(base.as_str()),
            builder,
            alloc,
        );
    }
    if let Some(next) = &def.next {
        set_or_clear_wml_val_child(&mut children, "next", Some(next.as_str()), builder, alloc);
    }
    if let Some(link) = &def.link {
        set_or_clear_wml_val_child(&mut children, "link", Some(link.as_str()), builder, alloc);
    }
    if let Some(prio) = def.ui_priority {
        let s = prio.to_string();
        set_or_clear_wml_val_child(&mut children, "uiPriority", Some(&s), builder, alloc);
    }
    set_or_clear_wml_flag_child(&mut children, "semiHidden", def.semi_hidden, builder, alloc);
    set_or_clear_wml_flag_child(
        &mut children,
        "unhideWhenUsed",
        def.unhide_when_used,
        builder,
        alloc,
    );
    set_or_clear_wml_flag_child(&mut children, "qFormat", def.quick_style, builder, alloc);

    let mut p_extra = Vec::new();
    let mut managed_complex = vec!["pBdr", "tabs", "numPr"];
    if !def.p_borders.is_empty() {
        p_extra.push(OoxmlNode::Element(build_paragraph_borders_container(
            &def.p_borders,
            builder,
            alloc,
        )));
    }
    if let Some(tabs_elem) = build_tabs_container(&def.p_tabs, &[], builder, alloc) {
        p_extra.push(OoxmlNode::Element(tabs_elem));
    }
    if let Some(ref num_pr) = def.p_num_pr {
        p_extra.push(OoxmlNode::Element(build_num_pr(
            num_pr.ilvl,
            &num_pr.num_id,
            builder,
            alloc,
        )));
    }
    if let Some(ppr) = update_simple_container(
        "pPr",
        None,
        Some(&def.p_pr),
        &managed_complex,
        p_extra,
        builder,
        alloc,
    ) {
        children.push(OoxmlNode::Element(ppr));
    }
    let _ = &mut managed_complex;
    if let Some(rpr) = update_simple_container(
        "rPr",
        None,
        Some(&def.r_pr),
        &[],
        Vec::new(),
        builder,
        alloc,
    ) {
        children.push(OoxmlNode::Element(rpr));
    }

    let tbl_extra = if def.tbl_borders.is_empty() {
        Vec::new()
    } else {
        vec![OoxmlNode::Element(build_borders_container(
            "tblBorders",
            &def.tbl_borders,
            &TableBorderEdge::TBL_ORDER,
            builder,
            alloc,
        ))]
    };
    if let Some(tbl_pr) = update_simple_container(
        "tblPr",
        None,
        Some(&def.tbl_pr),
        &["tblBorders"],
        tbl_extra,
        builder,
        alloc,
    ) {
        children.push(OoxmlNode::Element(tbl_pr));
    }
    if let Some(tr_pr) = update_simple_container(
        "trPr",
        None,
        Some(&def.tr_pr),
        &[],
        Vec::new(),
        builder,
        alloc,
    ) {
        children.push(OoxmlNode::Element(tr_pr));
    }
    let tc_extra = if def.tc_borders.is_empty() {
        Vec::new()
    } else {
        vec![OoxmlNode::Element(build_borders_container(
            "tcBorders",
            &def.tc_borders,
            &TableBorderEdge::TC_ORDER,
            builder,
            alloc,
        ))]
    };
    if let Some(tc_pr) = update_simple_container(
        "tcPr",
        None,
        Some(&def.tc_pr),
        &["tcBorders"],
        tc_extra,
        builder,
        alloc,
    ) {
        children.push(OoxmlNode::Element(tc_pr));
    }

    for cond in &def.tbl_style_pr {
        if let Some(cond_elem) = build_tbl_style_pr_from_spec(cond, builder, alloc) {
            children.push(OoxmlNode::Element(cond_elem));
        }
    }

    let sorted = sort_property_children("style", children);
    builder.generic_wml(alloc.alloc(), "style", attrs, sorted)
}

fn build_tbl_style_pr_from_spec(
    cond: &TableStyleConditional,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Option<Arc<OoxmlElement>> {
    let mut children = Vec::new();
    if let Some(ppr) = update_simple_container(
        "pPr",
        None,
        Some(&cond.p_pr),
        &[],
        Vec::new(),
        builder,
        alloc,
    ) {
        children.push(OoxmlNode::Element(ppr));
    }
    if let Some(rpr) = update_simple_container(
        "rPr",
        None,
        Some(&cond.r_pr),
        &[],
        Vec::new(),
        builder,
        alloc,
    ) {
        children.push(OoxmlNode::Element(rpr));
    }
    let tbl_extra = if cond.tbl_borders.is_empty() {
        Vec::new()
    } else {
        vec![OoxmlNode::Element(build_borders_container(
            "tblBorders",
            &cond.tbl_borders,
            &TableBorderEdge::TBL_ORDER,
            builder,
            alloc,
        ))]
    };
    if let Some(tbl_pr) = update_simple_container(
        "tblPr",
        None,
        Some(&cond.tbl_pr),
        &["tblBorders"],
        tbl_extra,
        builder,
        alloc,
    ) {
        children.push(OoxmlNode::Element(tbl_pr));
    }
    if let Some(tr_pr) = update_simple_container(
        "trPr",
        None,
        Some(&cond.tr_pr),
        &[],
        Vec::new(),
        builder,
        alloc,
    ) {
        children.push(OoxmlNode::Element(tr_pr));
    }
    let tc_extra = if cond.tc_borders.is_empty() {
        Vec::new()
    } else {
        vec![OoxmlNode::Element(build_borders_container(
            "tcBorders",
            &cond.tc_borders,
            &TableBorderEdge::TC_ORDER,
            builder,
            alloc,
        ))]
    };
    if let Some(tc_pr) = update_simple_container(
        "tcPr",
        None,
        Some(&cond.tc_pr),
        &["tcBorders"],
        tc_extra,
        builder,
        alloc,
    ) {
        children.push(OoxmlNode::Element(tc_pr));
    }
    if children.is_empty() {
        return None;
    }
    let sorted = sort_property_children("tblStylePr", children);
    Some(builder.generic_wml(
        alloc.alloc(),
        "tblStylePr",
        vec![builder.attr("type", cond.region.as_wml_str())],
        sorted,
    ))
}

fn find_style_elem<'a>(part: &'a OoxmlPart, style_id: &str) -> Option<&'a Arc<OoxmlElement>> {
    part.root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("style") && e.wml_attr("styleId") == Some(style_id))
}

fn style_kind_of(elem: &OoxmlElement) -> StyleKind {
    elem.wml_attr("type")
        .and_then(StyleKind::from_wml_str)
        .unwrap_or(StyleKind::Paragraph)
}

fn clear_default_for_kind(
    children: Vec<OoxmlNode>,
    kind: StyleKind,
    keep_style_id: Option<&str>,
) -> Vec<OoxmlNode> {
    children
        .into_iter()
        .map(|node| {
            let Some(elem) = node.as_element() else {
                return node;
            };
            if elem.is_wml("style")
                && style_kind_of(elem) == kind
                && elem.wml_attr("styleId") != keep_style_id
                && elem.wml_attr("default").is_some()
            {
                let attrs = remove_wml_attr(&elem.attributes, "default");
                OoxmlNode::Element(elem.with_attributes(attrs))
            } else {
                node
            }
        })
        .collect()
}

fn sort_styles_root_children(children: Vec<OoxmlNode>) -> Vec<OoxmlNode> {
    sort_property_children("styles", children)
}

fn apply_create_style(
    pkg: &mut OoxmlPackage,
    def: StyleDefinition,
) -> Result<StyleOpSummary, StoreRejection> {
    validate_style_definition(&def)?;

    if let Some(existing_part) = styles_part(pkg) {
        if find_style_elem(existing_part, &def.style_id).is_some() {
            return Err(StoreRejection::InvalidArgs(format!(
                "style `{}` already exists",
                def.style_id
            )));
        }
        if let Some(base_id) = &def.based_on {
            let base = find_style_elem(existing_part, base_id).ok_or_else(|| {
                StoreRejection::InvalidArgs(format!("based_on style `{base_id}` does not exist"))
            })?;
            if style_kind_of(base) != def.kind {
                return Err(StoreRejection::InvalidArgs(format!(
                    "based_on style `{base_id}` kind does not match `{}`",
                    def.style_id
                )));
            }
        }
    } else if let Some(base_id) = &def.based_on {
        return Err(StoreRejection::InvalidArgs(format!(
            "based_on style `{base_id}` does not exist"
        )));
    }

    let main_id = pkg.main_part_id().clone();
    let rels_id = rels_part_for(Some(&main_id)).map_err(map_store_err)?;
    let prev_rels_root = pkg.part(&rels_id).map(|p| Arc::clone(&p.root));

    let styles_id = ensure_styles_part(pkg).map_err(map_store_err)?;
    let part = pkg
        .part(&styles_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let mut alloc = NodeIdAllocator::from_part(&part);
    let builder = WmlBuilder::for_part(&part);

    let new_style = build_style_element_from_def(&def, &builder, &mut alloc);
    let created_id = new_style.id;

    let mut next_children = if def.is_default {
        clear_default_for_kind(part.root.children.to_vec(), def.kind, Some(&def.style_id))
    } else {
        part.root.children.to_vec()
    };
    next_children.push(OoxmlNode::Element(new_style));
    let sorted = sort_styles_root_children(next_children);
    let updated_part = OoxmlPart {
        part_id: part.part_id.clone(),
        content_type: part.content_type.clone(),
        root: part.root.with_children(sorted),
    };
    ensure_part(pkg, updated_part).map_err(map_store_err)?;

    let mut touched_parts = vec![styles_id];
    let rels_changed = pkg.part(&rels_id).is_some_and(|p| {
        prev_rels_root
            .as_ref()
            .is_none_or(|pr| !Arc::ptr_eq(pr, &p.root))
    });
    if rels_changed {
        push_unique_part(&mut touched_parts, rels_id);
    }

    Ok(StyleOpSummary {
        dirty_nodes: Vec::new(),
        created_nodes: vec![created_id],
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

fn validate_based_on_no_cycle(
    part: &OoxmlPart,
    target_id: &str,
    target_kind: StyleKind,
    candidate_base: &str,
) -> Result<(), StoreRejection> {
    if candidate_base == target_id {
        return Err(StoreRejection::CircularStyleBase);
    }
    let base_elem = find_style_elem(part, candidate_base).ok_or_else(|| {
        StoreRejection::InvalidArgs(format!("based_on style `{candidate_base}` does not exist"))
    })?;
    if style_kind_of(base_elem) != target_kind {
        return Err(StoreRejection::InvalidArgs(format!(
            "based_on style `{candidate_base}` has mismatched kind"
        )));
    }

    let mut visited = HashSet::new();
    let mut cur = Some(candidate_base.to_owned());
    for _ in 0..MAX_CYCLE_CHECK_STEPS {
        let Some(id) = cur else {
            return Ok(());
        };
        if id == target_id {
            return Err(StoreRejection::CircularStyleBase);
        }
        if !visited.insert(id.clone()) {
            return Ok(());
        }
        cur = find_style_elem(part, &id)
            .and_then(|e| find_wml_child(e, "basedOn"))
            .and_then(|b| b.wml_attr("val"))
            .map(str::to_owned);
    }
    Err(StoreRejection::CircularStyleBase)
}

fn validate_style_patch(patch: &StylePatch) -> Result<(), StoreRejection> {
    if let Some(name) = &patch.name {
        validate_non_empty_xml("style name", name)?;
    }
    if let Some(Some(base)) = &patch.based_on {
        validate_non_empty_xml("based_on", base)?;
    }
    if let Some(Some(next)) = &patch.next {
        validate_non_empty_xml("next", next)?;
    }
    if let Some(Some(link)) = &patch.link {
        validate_non_empty_xml("link", link)?;
    }
    if let Some(p_pr) = &patch.p_pr {
        validate_simple_properties(p_pr, "pPr")?;
        for prop in p_pr {
            validate_frame_pr_property(prop)?;
        }
    }
    if let Some(r_pr) = &patch.r_pr {
        validate_simple_properties(r_pr, "rPr")?;
    }
    if let Some(edges) = &patch.p_borders {
        validate_paragraph_borders(edges)?;
    }
    if let Some(stops) = &patch.p_tabs {
        validate_tab_stops(stops)?;
    }
    if let Some(Some(num_pr)) = &patch.p_num_pr {
        validate_style_num_pr(num_pr)?;
    }
    Ok(())
}

fn validate_style_num_pr(num_pr: &StyleNumPr) -> Result<(), StoreRejection> {
    validate_non_empty_xml("numId", &num_pr.num_id)?;
    if !num_pr.num_id.chars().all(|c| c.is_ascii_digit()) {
        return Err(StoreRejection::InvalidArgs(format!(
            "invalid style numId `{}`: expected numeric string",
            num_pr.num_id
        )));
    }
    if num_pr.ilvl > 8 {
        return Err(StoreRejection::InvalidArgs(format!(
            "style numPr ilvl {} out of bounds (0..=8)",
            num_pr.ilvl
        )));
    }
    Ok(())
}

struct StylePPrPatchRef<'a> {
    p_pr: Option<&'a [OoxmlProperty]>,
    p_borders: Option<&'a [BorderEdgeWrite]>,
    p_tabs: Option<&'a [TabStopWrite]>,
    p_num_pr: Option<Option<&'a StyleNumPr>>,
}

fn apply_ppr_patch_to_style(
    children: &mut Vec<OoxmlNode>,
    patches: &StylePPrPatchRef<'_>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    if patches.p_pr.is_none()
        && patches.p_borders.is_none()
        && patches.p_tabs.is_none()
        && patches.p_num_pr.is_none()
    {
        return;
    }
    let existing_ppr = children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("pPr"))
        .cloned();
    children.retain(|n| n.as_element().is_none_or(|e| !e.is_wml("pPr")));

    let mut managed_complex = Vec::new();
    let mut extra_complex = Vec::new();
    if let Some(edges) = patches.p_borders {
        managed_complex.push("pBdr");
        if !edges.is_empty() {
            extra_complex.push(OoxmlNode::Element(build_paragraph_borders_container(
                edges, builder, alloc,
            )));
        }
    }
    if let Some(stops) = patches.p_tabs {
        managed_complex.push("tabs");
        if let Some(tabs_elem) = build_tabs_container(stops, &[], builder, alloc) {
            extra_complex.push(OoxmlNode::Element(tabs_elem));
        }
    }
    if let Some(opt_num) = patches.p_num_pr {
        managed_complex.push("numPr");
        if let Some(num) = opt_num {
            extra_complex.push(OoxmlNode::Element(build_num_pr(
                num.ilvl,
                &num.num_id,
                builder,
                alloc,
            )));
        }
    }

    if let Some(updated_ppr) = update_simple_container(
        "pPr",
        existing_ppr.as_ref(),
        patches.p_pr,
        &managed_complex,
        extra_complex,
        builder,
        alloc,
    ) {
        children.push(OoxmlNode::Element(updated_ppr));
    }
}

fn apply_rpr_patch_to_container(
    children: &mut Vec<OoxmlNode>,
    r_pr_patch: Option<&[OoxmlProperty]>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    let Some(props) = r_pr_patch else {
        return;
    };
    let existing_rpr = children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("rPr"))
        .cloned();
    children.retain(|n| n.as_element().is_none_or(|e| !e.is_wml("rPr")));
    if let Some(updated_rpr) = update_simple_container(
        "rPr",
        existing_rpr.as_ref(),
        Some(props),
        &[],
        Vec::new(),
        builder,
        alloc,
    ) {
        children.push(OoxmlNode::Element(updated_rpr));
    }
}

fn apply_style_metadata_patch(
    children: &mut Vec<OoxmlNode>,
    patch: &StylePatch,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    if let Some(name) = &patch.name {
        set_or_clear_wml_val_child(children, "name", Some(name.as_str()), builder, alloc);
    }
    if let Some(base_opt) = &patch.based_on {
        set_or_clear_wml_val_child(children, "basedOn", base_opt.as_deref(), builder, alloc);
    }
    if let Some(next_opt) = &patch.next {
        set_or_clear_wml_val_child(children, "next", next_opt.as_deref(), builder, alloc);
    }
    if let Some(link_opt) = &patch.link {
        set_or_clear_wml_val_child(children, "link", link_opt.as_deref(), builder, alloc);
    }
    if let Some(prio_opt) = patch.ui_priority {
        let s = prio_opt.map(|v| v.to_string());
        set_or_clear_wml_val_child(children, "uiPriority", s.as_deref(), builder, alloc);
    }
    if let Some(q) = patch.quick_style {
        set_or_clear_wml_flag_child(children, "qFormat", q, builder, alloc);
    }
    if let Some(s) = patch.semi_hidden {
        set_or_clear_wml_flag_child(children, "semiHidden", s, builder, alloc);
    }
    if let Some(u) = patch.unhide_when_used {
        set_or_clear_wml_flag_child(children, "unhideWhenUsed", u, builder, alloc);
    }
}

fn replace_style_in_part(
    part: &OoxmlPart,
    style_id: &str,
    replacement: Option<Arc<OoxmlElement>>,
) -> OoxmlPart {
    let mut next_children = Vec::with_capacity(part.root.children.len());
    for child in &part.root.children {
        if let Some(elem) = child.as_element()
            && elem.is_wml("style")
            && elem.wml_attr("styleId") == Some(style_id)
        {
            if let Some(ref rep) = replacement {
                next_children.push(OoxmlNode::Element(Arc::clone(rep)));
            }
            continue;
        }
        next_children.push(child.clone());
    }
    OoxmlPart {
        part_id: part.part_id.clone(),
        content_type: part.content_type.clone(),
        root: part.root.with_children(next_children),
    }
}

fn apply_modify_style(
    pkg: &mut OoxmlPackage,
    style_id: &str,
    patch: StylePatch,
) -> Result<StyleOpSummary, StoreRejection> {
    validate_non_empty_xml("style_id", style_id)?;
    validate_style_patch(&patch)?;

    let styles_id = styles_part_id(pkg).ok_or(StoreRejection::NodeNotFound)?;
    let part = pkg
        .part(&styles_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let style_elem = find_style_elem(&part, style_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();

    if subtree_has_revision_markup(&style_elem) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    if let Some(Some(base_id)) = &patch.based_on {
        validate_based_on_no_cycle(&part, style_id, style_kind_of(&style_elem), base_id)?;
    }

    let mut alloc = NodeIdAllocator::from_part(&part);
    let builder = WmlBuilder::for_part(&part);
    let mut children = style_elem.children.to_vec();

    apply_style_metadata_patch(&mut children, &patch, &builder, &mut alloc);
    apply_ppr_patch_to_style(
        &mut children,
        &StylePPrPatchRef {
            p_pr: patch.p_pr.as_deref(),
            p_borders: patch.p_borders.as_deref(),
            p_tabs: patch.p_tabs.as_deref(),
            p_num_pr: patch.p_num_pr.as_ref().map(|o| o.as_ref()),
        },
        &builder,
        &mut alloc,
    );
    apply_rpr_patch_to_container(&mut children, patch.r_pr.as_deref(), &builder, &mut alloc);

    let sorted = sort_property_children("style", children);
    let updated_style = style_elem.with_children(sorted);
    let dirty_id = updated_style.id;
    let updated_part = replace_style_in_part(&part, style_id, Some(updated_style));
    ensure_part(pkg, updated_part).map_err(map_store_err)?;

    Ok(StyleOpSummary {
        dirty_nodes: vec![dirty_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![styles_id],
    })
}

fn is_protected_built_in_style(elem: &OoxmlElement, style_id: &str) -> bool {
    if style_id == "Normal" {
        return true;
    }
    let is_default = elem
        .wml_attr("default")
        .is_some_and(|v| !matches!(v, "0" | "false" | "off"));
    let is_custom = elem
        .wml_attr("customStyle")
        .is_some_and(|v| !matches!(v, "0" | "false" | "off"));
    is_default && !is_custom
}

fn reparent_styles_on_delete(
    part: &OoxmlPart,
    deleted_id: &str,
    grandparent: Option<&str>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> (OoxmlPart, Vec<NodeId>) {
    let mut dirty = Vec::new();
    let mut next_children = Vec::with_capacity(part.root.children.len());

    for child in &part.root.children {
        let Some(elem) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if !elem.is_wml("style") {
            next_children.push(child.clone());
            continue;
        }
        if elem.wml_attr("styleId") == Some(deleted_id) {
            continue;
        }

        let own_id = elem.wml_attr("styleId");
        let mut style_children = elem.children.to_vec();
        let mut changed = false;

        if find_wml_child(elem, "basedOn").and_then(|b| b.wml_attr("val")) == Some(deleted_id) {
            let effective_gp = grandparent.filter(|gp| Some(*gp) != own_id);
            set_or_clear_wml_val_child(
                &mut style_children,
                "basedOn",
                effective_gp,
                builder,
                alloc,
            );
            changed = true;
        }
        if find_wml_child(elem, "next").and_then(|n| n.wml_attr("val")) == Some(deleted_id) {
            set_or_clear_wml_val_child(&mut style_children, "next", None, builder, alloc);
            changed = true;
        }
        if find_wml_child(elem, "link").and_then(|l| l.wml_attr("val")) == Some(deleted_id) {
            set_or_clear_wml_val_child(&mut style_children, "link", None, builder, alloc);
            changed = true;
        }

        if changed {
            dirty.push(elem.id);
            let sorted = sort_property_children("style", style_children);
            next_children.push(OoxmlNode::Element(elem.with_children(sorted)));
        } else {
            next_children.push(child.clone());
        }
    }

    (
        OoxmlPart {
            part_id: part.part_id.clone(),
            content_type: part.content_type.clone(),
            root: part.root.with_children(next_children),
        },
        dirty,
    )
}

fn apply_delete_style(
    pkg: &mut OoxmlPackage,
    style_id: &str,
) -> Result<StyleOpSummary, StoreRejection> {
    validate_non_empty_xml("style_id", style_id)?;
    let styles_id = styles_part_id(pkg).ok_or(StoreRejection::NodeNotFound)?;
    let part = pkg
        .part(&styles_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let style_elem = find_style_elem(&part, style_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();

    if is_protected_built_in_style(&style_elem, style_id) {
        return Err(StoreRejection::BuiltInStyleProtected);
    }
    if subtree_has_revision_markup(&style_elem) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }

    let grandparent = find_wml_child(&style_elem, "basedOn")
        .and_then(|b| b.wml_attr("val"))
        .map(str::to_owned);
    let deleted_id = style_elem.id;
    let mut alloc = NodeIdAllocator::from_part(&part);
    let builder = WmlBuilder::for_part(&part);

    let (updated_part, dirty_nodes) = reparent_styles_on_delete(
        &part,
        style_id,
        grandparent.as_deref(),
        &builder,
        &mut alloc,
    );
    ensure_part(pkg, updated_part).map_err(map_store_err)?;
    let mut touched_parts = vec![styles_id];
    for pid in remove_style_shortcut(pkg, style_id)? {
        push_unique_part(&mut touched_parts, pid);
    }

    Ok(StyleOpSummary {
        dirty_nodes,
        created_nodes: Vec::new(),
        deleted_nodes: vec![deleted_id],
        touched_parts,
    })
}

fn rekey_style_refs_in_styles_part(
    part: &OoxmlPart,
    old_id: &str,
    new_name: &str,
    new_id: Option<&str>,
) -> (OoxmlPart, Vec<NodeId>) {
    let mut alloc = NodeIdAllocator::from_part(part);
    let builder = WmlBuilder::for_part(part);
    let mut dirty = Vec::new();
    let mut next_children = Vec::with_capacity(part.root.children.len());

    for child in &part.root.children {
        let Some(elem) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if !elem.is_wml("style") {
            next_children.push(child.clone());
            continue;
        }
        let is_target = elem.wml_attr("styleId") == Some(old_id);
        let mut style_children = elem.children.to_vec();
        let mut changed = false;

        if is_target {
            set_or_clear_wml_val_child(
                &mut style_children,
                "name",
                Some(new_name),
                &builder,
                &mut alloc,
            );
            changed = true;
        }
        if let Some(nid) = new_id {
            for tag in ["basedOn", "next", "link"] {
                if find_wml_child(elem, tag).and_then(|c| c.wml_attr("val")) == Some(old_id) {
                    set_or_clear_wml_val_child(
                        &mut style_children,
                        tag,
                        Some(nid),
                        &builder,
                        &mut alloc,
                    );
                    changed = true;
                }
            }
        }

        let next_attrs = if is_target && let Some(nid) = new_id {
            changed = true;
            upsert_wml_attr(&elem.attributes, "styleId", nid.to_owned(), &builder)
        } else {
            elem.attributes.to_vec()
        };

        if changed {
            dirty.push(elem.id);
            let sorted = sort_property_children("style", style_children);
            let updated = builder
                .with_updated_attrs(elem, next_attrs, None)
                .with_children(sorted);
            next_children.push(OoxmlNode::Element(updated));
        } else {
            next_children.push(child.clone());
        }
    }

    (
        OoxmlPart {
            part_id: part.part_id.clone(),
            content_type: part.content_type.clone(),
            root: part.root.with_children(next_children),
        },
        dirty,
    )
}

fn is_revision_history_container(elem: &OoxmlElement) -> bool {
    elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "pPrChange"
                | "rPrChange"
                | "tblPrChange"
                | "tblPrExChange"
                | "trPrChange"
                | "tcPrChange"
        )
}

fn rekey_style_refs_in_element(
    elem: &Arc<OoxmlElement>,
    old_id: &str,
    new_id: &str,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Option<Arc<OoxmlElement>> {
    if is_revision_history_container(elem) {
        return None;
    }
    if elem.namespace == XmlNamespace::Wml
        && matches!(elem.local_name.as_ref(), "pStyle" | "rStyle" | "tblStyle")
        && elem.wml_attr("val") == Some(old_id)
    {
        let attrs = upsert_wml_attr(&elem.attributes, "val", new_id.to_owned(), builder);
        return Some(builder.with_updated_attrs(elem, attrs, Some(alloc.alloc())));
    }

    let mut any_changed = false;
    let mut next_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        match child {
            OoxmlNode::Element(ce) => {
                if let Some(updated_child) =
                    rekey_style_refs_in_element(ce, old_id, new_id, builder, alloc)
                {
                    any_changed = true;
                    next_children.push(OoxmlNode::Element(updated_child));
                } else {
                    next_children.push(child.clone());
                }
            }
            OoxmlNode::Text(_) => next_children.push(child.clone()),
        }
    }
    any_changed.then(|| elem.with_children(next_children))
}

fn apply_rename_style(
    pkg: &mut OoxmlPackage,
    style_id: &str,
    new_name: &str,
    new_style_id: Option<&str>,
) -> Result<StyleOpSummary, StoreRejection> {
    validate_non_empty_xml("style_id", style_id)?;
    validate_non_empty_xml("new_name", new_name)?;

    let effective_new_id = match new_style_id {
        Some(nid) => {
            validate_non_empty_xml("new_style_id", nid)?;
            (nid != style_id).then_some(nid)
        }
        None => None,
    };

    let styles_id = styles_part_id(pkg).ok_or(StoreRejection::NodeNotFound)?;
    let part = pkg
        .part(&styles_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let style_elem = find_style_elem(&part, style_id).ok_or(StoreRejection::NodeNotFound)?;
    if subtree_has_revision_markup(style_elem) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    if let Some(nid) = effective_new_id
        && find_style_elem(&part, nid).is_some()
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "target style_id `{nid}` already exists"
        )));
    }

    let (updated_styles, mut dirty_nodes) =
        rekey_style_refs_in_styles_part(&part, style_id, new_name, effective_new_id);
    ensure_part(pkg, updated_styles).map_err(map_store_err)?;
    let mut touched_parts = vec![styles_id.clone()];

    if let Some(nid) = effective_new_id {
        let candidate_ids: Vec<PartId> = pkg
            .parts()
            .iter()
            .filter(|(pid, p)| *pid != &styles_id && p.root.namespace == XmlNamespace::Wml)
            .map(|(pid, _)| pid.clone())
            .collect();
        for pid in candidate_ids {
            let Some(story_part) = pkg.part(&pid).cloned() else {
                continue;
            };
            let mut alloc = NodeIdAllocator::from_part(&story_part);
            let builder = WmlBuilder::for_part(&story_part);
            if let Some(updated_root) =
                rekey_style_refs_in_element(&story_part.root, style_id, nid, &builder, &mut alloc)
            {
                dirty_nodes.push(updated_root.id);
                let updated_part = OoxmlPart {
                    part_id: story_part.part_id.clone(),
                    content_type: story_part.content_type.clone(),
                    root: updated_root,
                };
                ensure_part(pkg, updated_part).map_err(map_store_err)?;
                push_unique_part(&mut touched_parts, pid);
            }
        }
        for pid in rename_style_shortcut(pkg, style_id, nid)? {
            push_unique_part(&mut touched_parts, pid);
        }
    }

    Ok(StyleOpSummary {
        dirty_nodes,
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

fn validate_table_style_patch(patch: &TableStylePatch) -> Result<(), StoreRejection> {
    if patch.remove_region && patch.region.is_none() {
        return Err(StoreRejection::InvalidArgs(
            "remove_region requires region = Some(...)".to_owned(),
        ));
    }
    if patch.region.is_some() && (patch.row_band_size.is_some() || patch.col_band_size.is_some()) {
        return Err(StoreRejection::InvalidArgs(
            "row_band_size and col_band_size only apply to the base table style (region = None)"
                .to_owned(),
        ));
    }
    if let Some(borders) = &patch.tbl_borders {
        validate_table_borders(borders, false)?;
    }
    if let Some(borders) = &patch.tc_borders {
        validate_table_borders(borders, true)?;
    }
    if let Some(Some(hex)) = &patch.cell_fill_hex {
        normalize_hex_fill(hex)?;
    }
    if let Some(Some(hex)) = &patch.tbl_fill_hex {
        normalize_hex_fill(hex)?;
    }
    if let Some(props) = &patch.p_pr {
        validate_simple_properties(props, "pPr")?;
    }
    if let Some(props) = &patch.r_pr {
        validate_simple_properties(props, "rPr")?;
    }
    if let Some(props) = &patch.tbl_pr {
        validate_simple_properties(props, "tblPr")?;
    }
    if let Some(props) = &patch.tr_pr {
        validate_simple_properties(props, "trPr")?;
    }
    if let Some(props) = &patch.tc_pr {
        validate_simple_properties(props, "tcPr")?;
    }
    Ok(())
}

fn apply_tbl_pr_patch(
    children: &mut Vec<OoxmlNode>,
    patch: &TableStylePatch,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<(), StoreRejection> {
    if patch.tbl_pr.is_none()
        && patch.tbl_borders.is_none()
        && patch.tbl_fill_hex.is_none()
        && patch.row_band_size.is_none()
        && patch.col_band_size.is_none()
    {
        return Ok(());
    }
    let existing = children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("tblPr"))
        .cloned();
    children.retain(|n| n.as_element().is_none_or(|e| !e.is_wml("tblPr")));

    let mut managed = Vec::new();
    let mut extra = Vec::new();
    if let Some(borders) = &patch.tbl_borders {
        managed.push("tblBorders");
        if !borders.is_empty() {
            extra.push(OoxmlNode::Element(build_borders_container(
                "tblBorders",
                borders,
                &TableBorderEdge::TBL_ORDER,
                builder,
                alloc,
            )));
        }
    }
    if let Some(fill_opt) = &patch.tbl_fill_hex {
        managed.push("shd");
        let norm = fill_opt.as_deref().map(normalize_hex_fill).transpose()?;
        let prev_shd = existing.as_ref().and_then(|e| find_wml_child(e, "shd"));
        set_or_clear_shd_child(&mut extra, prev_shd, &norm, builder, alloc);
    }
    if let Some(rband) = patch.row_band_size {
        managed.push("tblStyleRowBandSize");
        let s = rband.map(|v| v.to_string());
        set_or_clear_wml_val_child(
            &mut extra,
            "tblStyleRowBandSize",
            s.as_deref(),
            builder,
            alloc,
        );
    }
    if let Some(cband) = patch.col_band_size {
        managed.push("tblStyleColBandSize");
        let s = cband.map(|v| v.to_string());
        set_or_clear_wml_val_child(
            &mut extra,
            "tblStyleColBandSize",
            s.as_deref(),
            builder,
            alloc,
        );
    }

    if let Some(updated) = update_simple_container(
        "tblPr",
        existing.as_ref(),
        patch.tbl_pr.as_deref(),
        &managed,
        extra,
        builder,
        alloc,
    ) {
        children.push(OoxmlNode::Element(updated));
    }
    Ok(())
}

fn apply_tc_pr_patch(
    children: &mut Vec<OoxmlNode>,
    patch: &TableStylePatch,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<(), StoreRejection> {
    if patch.tc_pr.is_none()
        && patch.tc_borders.is_none()
        && patch.cell_fill_hex.is_none()
        && patch.cell_vertical_align.is_none()
    {
        return Ok(());
    }
    let existing = children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("tcPr"))
        .cloned();
    children.retain(|n| n.as_element().is_none_or(|e| !e.is_wml("tcPr")));

    let mut managed = Vec::new();
    let mut extra = Vec::new();
    if let Some(borders) = &patch.tc_borders {
        managed.push("tcBorders");
        if !borders.is_empty() {
            extra.push(OoxmlNode::Element(build_borders_container(
                "tcBorders",
                borders,
                &TableBorderEdge::TC_ORDER,
                builder,
                alloc,
            )));
        }
    }
    if let Some(fill_opt) = &patch.cell_fill_hex {
        managed.push("shd");
        let norm = fill_opt.as_deref().map(normalize_hex_fill).transpose()?;
        let prev_shd = existing.as_ref().and_then(|e| find_wml_child(e, "shd"));
        set_or_clear_shd_child(&mut extra, prev_shd, &norm, builder, alloc);
    }
    if let Some(valign_opt) = patch.cell_vertical_align {
        managed.push("vAlign");
        let v = valign_opt.map(TableCellVerticalAlignment::as_wml_str);
        set_or_clear_wml_val_child(&mut extra, "vAlign", v, builder, alloc);
    }

    if let Some(updated) = update_simple_container(
        "tcPr",
        existing.as_ref(),
        patch.tc_pr.as_deref(),
        &managed,
        extra,
        builder,
        alloc,
    ) {
        children.push(OoxmlNode::Element(updated));
    }
    Ok(())
}

fn apply_tr_pr_patch(
    children: &mut Vec<OoxmlNode>,
    tr_pr_patch: Option<&[OoxmlProperty]>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    let Some(props) = tr_pr_patch else {
        return;
    };
    let existing = children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("trPr"))
        .cloned();
    children.retain(|n| n.as_element().is_none_or(|e| !e.is_wml("trPr")));
    if let Some(updated) = update_simple_container(
        "trPr",
        existing.as_ref(),
        Some(props),
        &[],
        Vec::new(),
        builder,
        alloc,
    ) {
        children.push(OoxmlNode::Element(updated));
    }
}

fn apply_table_style_containers(
    children: &mut Vec<OoxmlNode>,
    patch: &TableStylePatch,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<(), StoreRejection> {
    apply_ppr_patch_to_style(
        children,
        &StylePPrPatchRef {
            p_pr: patch.p_pr.as_deref(),
            p_borders: None,
            p_tabs: None,
            p_num_pr: None,
        },
        builder,
        alloc,
    );
    apply_rpr_patch_to_container(children, patch.r_pr.as_deref(), builder, alloc);
    apply_tbl_pr_patch(children, patch, builder, alloc)?;
    apply_tr_pr_patch(children, patch.tr_pr.as_deref(), builder, alloc);
    apply_tc_pr_patch(children, patch, builder, alloc)?;
    Ok(())
}

fn apply_modify_table_style(
    pkg: &mut OoxmlPackage,
    style_id: &str,
    patch: TableStylePatch,
) -> Result<StyleOpSummary, StoreRejection> {
    validate_non_empty_xml("style_id", style_id)?;
    validate_table_style_patch(&patch)?;

    let styles_id = styles_part_id(pkg).ok_or(StoreRejection::NodeNotFound)?;
    let part = pkg
        .part(&styles_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let style_elem = find_style_elem(&part, style_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();

    if style_kind_of(&style_elem) != StyleKind::Table {
        return Err(StoreRejection::InvalidOperation(format!(
            "style `{style_id}` is not a table style"
        )));
    }
    if subtree_has_revision_markup(&style_elem) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }

    let mut alloc = NodeIdAllocator::from_part(&part);
    let builder = WmlBuilder::for_part(&part);
    let mut style_children = style_elem.children.to_vec();

    if let Some(region) = patch.region {
        let region_str = region.as_wml_str();
        let existing_idx = style_children.iter().position(|n| {
            n.as_element()
                .is_some_and(|e| e.is_wml("tblStylePr") && e.wml_attr("type") == Some(region_str))
        });

        if patch.remove_region {
            if let Some(idx) = existing_idx {
                style_children.remove(idx);
            }
        } else {
            let existing_cond =
                existing_idx.and_then(|idx| style_children[idx].as_element().cloned());
            let mut cond_children = existing_cond
                .as_ref()
                .map_or_else(Vec::new, |e| e.children.to_vec());
            apply_table_style_containers(&mut cond_children, &patch, &builder, &mut alloc)?;
            let sorted_cond = sort_property_children("tblStylePr", cond_children);
            match (existing_idx, existing_cond) {
                (Some(idx), Some(prev)) => {
                    if sorted_cond.is_empty() {
                        style_children.remove(idx);
                    } else {
                        style_children[idx] = OoxmlNode::Element(prev.with_children(sorted_cond));
                    }
                }
                (_, None) if !sorted_cond.is_empty() => {
                    let new_cond = builder.generic_wml(
                        alloc.alloc(),
                        "tblStylePr",
                        vec![builder.attr("type", region_str)],
                        sorted_cond,
                    );
                    style_children.push(OoxmlNode::Element(new_cond));
                }
                _ => {}
            }
        }
    } else {
        apply_table_style_containers(&mut style_children, &patch, &builder, &mut alloc)?;
    }

    let sorted = sort_property_children("style", style_children);
    let updated_style = style_elem.with_children(sorted);
    let dirty_id = updated_style.id;
    let updated_part = replace_style_in_part(&part, style_id, Some(updated_style));
    ensure_part(pkg, updated_part).map_err(map_store_err)?;

    Ok(StyleOpSummary {
        dirty_nodes: vec![dirty_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![styles_id],
    })
}

fn collect_used_non_wml_prefixes(elem: &OoxmlElement, out: &mut HashSet<String>) {
    if elem.namespace != XmlNamespace::Wml
        && elem.namespace != XmlNamespace::None
        && let Some(p) = prefix_name(elem)
    {
        out.insert(p.to_owned());
    }
    for attr in &elem.attributes {
        if attr.namespace != XmlNamespace::Wml
            && attr.namespace != XmlNamespace::None
            && let Some(p) = attr.prefix.as_deref()
        {
            out.insert(p.to_owned());
        }
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_used_non_wml_prefixes(ce, out);
        }
    }
}

fn prefix_name(elem: &OoxmlElement) -> Option<&str> {
    match elem.prefix_tag {
        PrefixTag::None => None,
        PrefixTag::Custom => elem
            .meta
            .as_deref()
            .and_then(|m| m.custom_prefix.as_deref()),
        tag => tag.as_str(),
    }
}

fn merge_needed_root_bindings(
    target_root: &Arc<OoxmlElement>,
    source_root: &OoxmlElement,
    imported_subtrees: &[&Arc<OoxmlElement>],
) -> Arc<OoxmlElement> {
    let mut used_prefixes = HashSet::new();
    for sub in imported_subtrees {
        collect_used_non_wml_prefixes(sub, &mut used_prefixes);
    }
    if used_prefixes.is_empty() {
        return Arc::clone(target_root);
    }

    let mut bindings = target_root.namespace_bindings().to_vec();
    let mut added = false;
    for b in source_root.namespace_bindings() {
        if !b.prefix.is_empty()
            && used_prefixes.contains(&b.prefix)
            && !bindings.iter().any(|tb| tb.prefix == b.prefix)
        {
            bindings.push(b.clone());
            added = true;
        }
    }
    if !added {
        return Arc::clone(target_root);
    }
    let custom_prefix = target_root
        .meta
        .as_deref()
        .and_then(|m| m.custom_prefix.clone());
    Arc::new(OoxmlElement {
        id: target_root.id,
        kind: target_root.kind,
        prefix_tag: target_root.prefix_tag,
        namespace: target_root.namespace.clone(),
        local_name: Arc::clone(&target_root.local_name),
        meta: ElementMeta::from_parts(custom_prefix, Arc::from(bindings)),
        attributes: target_root.attributes.clone(),
        children: target_root.children.clone(),
    })
}

fn style_kind_index(kind: StyleKind) -> usize {
    match kind {
        StyleKind::Paragraph => 0,
        StyleKind::Character => 1,
        StyleKind::Table => 2,
        StyleKind::Numbering => 3,
    }
}

fn build_source_style_index(
    source_part: &OoxmlPart,
) -> (Vec<&str>, HashMap<&str, &Arc<OoxmlElement>>) {
    let mut ordered_ids = Vec::new();
    let mut by_id = HashMap::new();
    for child in &source_part.root.children {
        if let Some(elem) = child.as_element()
            && elem.is_wml("style")
            && let Some(sid) = elem.wml_attr("styleId")
            && let Entry::Vacant(slot) = by_id.entry(sid)
        {
            slot.insert(elem);
            ordered_ids.push(sid);
        }
    }
    (ordered_ids, by_id)
}

fn topological_based_on_order(
    ordered_ids: &[&str],
    closure: &HashSet<&str>,
    by_id: &HashMap<&str, &Arc<OoxmlElement>>,
) -> Vec<String> {
    // Iterative post-order DFS over `basedOn` dependencies within `closure`, preserving source order.
    let mut result = Vec::with_capacity(closure.len());
    let mut emitted: HashSet<&str> = HashSet::with_capacity(closure.len());
    let mut visiting: HashSet<&str> = HashSet::new();
    let mut stack: Vec<(&str, bool)> = Vec::new();

    for &root_id in ordered_ids {
        if !closure.contains(root_id) || emitted.contains(root_id) {
            continue;
        }
        stack.push((root_id, false));
        while let Some((cur, expanded)) = stack.pop() {
            if expanded {
                visiting.remove(cur);
                if emitted.insert(cur) {
                    result.push(cur.to_owned());
                }
                continue;
            }
            if emitted.contains(cur) || !visiting.insert(cur) {
                continue;
            }
            stack.push((cur, true));
            if let Some(elem) = by_id.get(cur)
                && let Some(base) = find_wml_child(elem, "basedOn").and_then(|b| b.wml_attr("val"))
                && closure.contains(base)
                && !emitted.contains(base)
                && !visiting.contains(base)
            {
                stack.push((base, false));
            }
        }
    }
    result
}

fn collect_import_closure(
    source_part: &OoxmlPart,
    requested_ids: Option<&[String]>,
) -> Result<Vec<String>, StoreRejection> {
    let (ordered_ids, by_id) = build_source_style_index(source_part);

    let mut queue: VecDeque<&str> = match requested_ids {
        Some(ids) => {
            let mut seeds = VecDeque::with_capacity(ids.len());
            for id in ids {
                validate_non_empty_xml("style_id", id)?;
                if !by_id.contains_key(id.as_str()) {
                    return Err(StoreRejection::NodeNotFound);
                }
                seeds.push_back(id.as_str());
            }
            seeds
        }
        None => ordered_ids.iter().copied().collect(),
    };

    let mut closure: HashSet<&str> = HashSet::new();
    while let Some(sid) = queue.pop_front() {
        if !closure.insert(sid) {
            continue;
        }
        let Some(elem) = by_id.get(sid) else {
            continue;
        };
        for tag in ["basedOn", "next", "link"] {
            if let Some(dep) = find_wml_child(elem, tag).and_then(|c| c.wml_attr("val"))
                && !dep.is_empty()
                && by_id.contains_key(dep)
                && !closure.contains(dep)
            {
                queue.push_back(dep);
            }
        }
    }

    Ok(topological_based_on_order(&ordered_ids, &closure, &by_id))
}

fn apply_imported_styles(
    mut next_children: Vec<OoxmlNode>,
    to_write_ids: &[String],
    source_style_map: &HashMap<&str, &Arc<OoxmlElement>>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> (Vec<OoxmlNode>, Vec<String>) {
    let mut target_pos_by_id: HashMap<String, usize> = HashMap::with_capacity(next_children.len());
    for (idx, child) in next_children.iter().enumerate() {
        if let Some(elem) = child.as_element()
            && elem.is_wml("style")
            && let Some(sid) = elem.wml_attr("styleId")
        {
            target_pos_by_id.entry(sid.to_owned()).or_insert(idx);
        }
    }

    let mut defaults_cleared = [false; 4];
    let mut prev_default_pos: [Option<usize>; 4] = [None; 4];
    let mut imported_style_ids = Vec::with_capacity(to_write_ids.len());

    for id in to_write_ids {
        let Some(&src_elem) = source_style_map.get(id.as_str()) else {
            continue;
        };
        let adapted = adapt_wml_subtree(src_elem, builder, alloc, true, false);
        let is_default = adapted
            .wml_attr("default")
            .is_some_and(|v| !matches!(v, "0" | "false" | "off"));
        let kind = style_kind_of(&adapted);

        let pos = if let Some(&existing_pos) = target_pos_by_id.get(id.as_str()) {
            next_children[existing_pos] = OoxmlNode::Element(adapted);
            existing_pos
        } else {
            let new_pos = next_children.len();
            next_children.push(OoxmlNode::Element(adapted));
            target_pos_by_id.insert(id.clone(), new_pos);
            new_pos
        };

        if is_default {
            let k_idx = style_kind_index(kind);
            if !defaults_cleared[k_idx] {
                next_children = clear_default_for_kind(next_children, kind, Some(id.as_str()));
                defaults_cleared[k_idx] = true;
            } else if let Some(prev_pos) = prev_default_pos[k_idx]
                && prev_pos != pos
                && let Some(prev_elem) = next_children[prev_pos].as_element()
                && prev_elem.wml_attr("default").is_some()
            {
                let attrs = remove_wml_attr(&prev_elem.attributes, "default");
                next_children[prev_pos] = OoxmlNode::Element(prev_elem.with_attributes(attrs));
            }
            prev_default_pos[k_idx] = Some(pos);
        }
        imported_style_ids.push(id.clone());
    }

    (next_children, imported_style_ids)
}

/// Imports styles (including transitive `basedOn`/`next`/`link` dependencies) and optional
/// `w:docDefaults` from `source` directly into `pkg`.
pub fn import_styles_from_template(
    pkg: &mut OoxmlPackage,
    source: &OoxmlPackage,
    style_ids: Option<&[String]>,
    include_doc_defaults: bool,
    overwrite_existing: bool,
) -> Result<StyleImportReport, StoreRejection> {
    if let Some(ids) = style_ids {
        for id in ids {
            validate_non_empty_xml("style_id", id)?;
        }
        if ids.is_empty() && !include_doc_defaults {
            return Ok(StyleImportReport::default());
        }
    }

    let Some(source_part) = styles_part(source).cloned() else {
        if style_ids.is_some_and(|ids| !ids.is_empty()) {
            return Err(StoreRejection::NodeNotFound);
        }
        return Ok(StyleImportReport::default());
    };

    let selected_ids = collect_import_closure(&source_part, style_ids)?;
    let source_doc_defaults = include_doc_defaults
        .then(|| find_wml_child(&source_part.root, "docDefaults").cloned())
        .flatten();

    let existing_target_ids: HashSet<String> = styles_part(pkg)
        .map(|p| {
            p.root
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|e| e.is_wml("style"))
                .filter_map(|e| e.wml_attr("styleId").map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();

    let mut to_write_ids = Vec::new();
    let mut skipped_style_ids = Vec::new();
    for id in &selected_ids {
        if existing_target_ids.contains(id) && !overwrite_existing {
            skipped_style_ids.push(id.clone());
        } else {
            to_write_ids.push(id.clone());
        }
    }

    if to_write_ids.is_empty() && source_doc_defaults.is_none() {
        return Ok(StyleImportReport {
            imported_style_ids: Vec::new(),
            skipped_style_ids,
            imported_doc_defaults: false,
            touched_parts: Vec::new(),
        });
    }

    let main_id = pkg.main_part_id().clone();
    let rels_id = rels_part_for(Some(&main_id)).map_err(map_store_err)?;
    let prev_rels_root = pkg.part(&rels_id).map(|p| Arc::clone(&p.root));

    let styles_id = ensure_styles_part(pkg).map_err(map_store_err)?;
    let target_part = pkg
        .part(&styles_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();

    let mut subtrees_for_bindings: Vec<&Arc<OoxmlElement>> = Vec::new();
    if let Some(ref dd) = source_doc_defaults {
        subtrees_for_bindings.push(dd);
    }
    let (_, source_by_id) = build_source_style_index(&source_part);
    let mut source_style_map: HashMap<&str, &Arc<OoxmlElement>> =
        HashMap::with_capacity(to_write_ids.len());
    for id in &to_write_ids {
        if let Some(&elem) = source_by_id.get(id.as_str()) {
            source_style_map.insert(id.as_str(), elem);
            subtrees_for_bindings.push(elem);
        }
    }

    let next_root_header =
        merge_needed_root_bindings(&target_part.root, &source_part.root, &subtrees_for_bindings);
    let mut alloc = NodeIdAllocator::from_part(&target_part);
    let builder = WmlBuilder::for_part(&OoxmlPart {
        part_id: target_part.part_id.clone(),
        content_type: target_part.content_type.clone(),
        root: Arc::clone(&next_root_header),
    });

    let mut next_children = target_part.root.children.to_vec();
    let imported_doc_defaults = if let Some(ref dd) = source_doc_defaults {
        next_children.retain(|n| n.as_element().is_none_or(|e| !e.is_wml("docDefaults")));
        let adapted_dd = adapt_wml_subtree(dd, &builder, &mut alloc, true, false);
        next_children.insert(0, OoxmlNode::Element(adapted_dd));
        true
    } else {
        false
    };

    let (next_children, imported_style_ids) = apply_imported_styles(
        next_children,
        &to_write_ids,
        &source_style_map,
        &builder,
        &mut alloc,
    );

    let sorted = sort_styles_root_children(next_children);
    let updated_part = OoxmlPart {
        part_id: target_part.part_id.clone(),
        content_type: target_part.content_type.clone(),
        root: next_root_header.with_children(sorted),
    };
    ensure_part(pkg, updated_part).map_err(map_store_err)?;

    let mut touched_parts = vec![styles_id];
    let rels_changed = pkg.part(&rels_id).is_some_and(|p| {
        prev_rels_root
            .as_ref()
            .is_none_or(|pr| !Arc::ptr_eq(pr, &p.root))
    });
    if rels_changed {
        push_unique_part(&mut touched_parts, rels_id);
    }

    Ok(StyleImportReport {
        imported_style_ids,
        skipped_style_ids,
        imported_doc_defaults,
        touched_parts,
    })
}

pub(crate) fn apply_style_op(
    pkg: &mut OoxmlPackage,
    op: StyleOp,
) -> Result<StyleOpSummary, StoreRejection> {
    match op {
        StyleOp::CreateStyle(def) => apply_create_style(pkg, def),
        StyleOp::ModifyStyle { style_id, patch } => apply_modify_style(pkg, &style_id, patch),
        StyleOp::DeleteStyle { style_id } => apply_delete_style(pkg, &style_id),
        StyleOp::RenameStyle {
            style_id,
            new_name,
            new_style_id,
        } => apply_rename_style(pkg, &style_id, &new_name, new_style_id.as_deref()),
        StyleOp::ModifyTableStyle { style_id, patch } => {
            apply_modify_table_style(pkg, &style_id, patch)
        }
        StyleOp::ImportStylesFromTemplate {
            source,
            style_ids,
            include_doc_defaults,
            overwrite_existing,
        } => {
            let report = import_styles_from_template(
                pkg,
                &source,
                style_ids.as_deref(),
                include_doc_defaults,
                overwrite_existing,
            )?;
            Ok(StyleOpSummary {
                dirty_nodes: Vec::new(),
                created_nodes: Vec::new(),
                deleted_nodes: Vec::new(),
                touched_parts: report.touched_parts,
            })
        }
        StyleOp::SetDocDefaultsLanguage {
            lang,
            east_asia,
            bidi,
        } => apply_set_doc_defaults_language(pkg, lang, east_asia, bidi),
        StyleOp::SetStyleShortcut {
            style_id,
            kcm_primary,
        } => apply_set_style_shortcut(pkg, &style_id, kcm_primary),
        StyleOp::SetLatentStyles(spec) => {
            let touched = write_latent_styles_tracked(pkg, &spec)?;
            Ok(StyleOpSummary {
                dirty_nodes: Vec::new(),
                created_nodes: Vec::new(),
                deleted_nodes: Vec::new(),
                touched_parts: touched,
            })
        }
        StyleOp::UpsertLatentStyleException(exception) => {
            let touched = upsert_latent_style_exception_tracked(pkg, exception)?;
            Ok(StyleOpSummary {
                dirty_nodes: Vec::new(),
                created_nodes: Vec::new(),
                deleted_nodes: Vec::new(),
                touched_parts: touched,
            })
        }
    }
}

fn apply_set_style_shortcut(
    pkg: &mut OoxmlPackage,
    style_id: &str,
    kcm_primary: Option<u16>,
) -> Result<StyleOpSummary, StoreRejection> {
    validate_non_empty_xml("style_id", style_id)?;
    let has_style = styles_part(pkg).is_some_and(|p| find_style_elem(p, style_id).is_some());
    if !has_style {
        return Err(StoreRejection::NodeNotFound);
    }
    let touched_parts = upsert_style_shortcut(pkg, style_id, kcm_primary)?;
    Ok(StyleOpSummary {
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

fn apply_set_doc_defaults_language(
    pkg: &mut OoxmlPackage,
    lang: Option<Option<String>>,
    east_asia: Option<Option<String>>,
    bidi: Option<Option<String>>,
) -> Result<StyleOpSummary, StoreRejection> {
    for opt in [&lang, &east_asia, &bidi] {
        if let Some(Some(v)) = opt {
            validate_non_empty_xml("lang", v)?;
        }
    }
    let main_id = pkg.main_part_id().clone();
    let rels_id = rels_part_for(Some(&main_id)).map_err(map_store_err)?;
    let prev_rels_root = pkg.part(&rels_id).map(|p| Arc::clone(&p.root));
    let styles_id = ensure_styles_part(pkg).map_err(map_store_err)?;
    let part = pkg
        .part(&styles_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let mut alloc = NodeIdAllocator::from_part(&part);
    let builder = WmlBuilder::for_part(&part);

    let dd_existing = find_wml_child(&part.root, "docDefaults").cloned();
    let dd_children = dd_existing
        .as_ref()
        .map(|e| e.children.to_vec())
        .unwrap_or_default();
    let rpr_def_existing = dd_children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("rPrDefault"))
        .cloned();
    let rpr_def_children = rpr_def_existing
        .as_ref()
        .map(|e| e.children.to_vec())
        .unwrap_or_default();
    let rpr_existing = rpr_def_children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("rPr"))
        .cloned();
    let mut rpr_children = rpr_existing
        .as_ref()
        .map(|e| e.children.to_vec())
        .unwrap_or_default();

    let existing_lang = rpr_children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("lang"));
    let mut val_attr = existing_lang.and_then(|e| e.wml_attr("val").map(str::to_owned));
    let mut ea_attr = existing_lang.and_then(|e| e.wml_attr("eastAsia").map(str::to_owned));
    let mut bidi_attr = existing_lang.and_then(|e| e.wml_attr("bidi").map(str::to_owned));
    if let Some(v) = lang {
        val_attr = v;
    }
    if let Some(v) = east_asia {
        ea_attr = v;
    }
    if let Some(v) = bidi {
        bidi_attr = v;
    }
    rpr_children.retain(|n| n.as_element().is_none_or(|e| !e.is_wml("lang")));
    if val_attr.is_some() || ea_attr.is_some() || bidi_attr.is_some() {
        let mut attrs = Vec::new();
        if let Some(v) = val_attr {
            attrs.push(("val".to_owned(), v));
        }
        if let Some(v) = ea_attr {
            attrs.push(("eastAsia".to_owned(), v));
        }
        if let Some(v) = bidi_attr {
            attrs.push(("bidi".to_owned(), v));
        }
        let prop = OoxmlProperty::with_attrs("lang", attrs);
        rpr_children.push(OoxmlNode::Element(build_simple_prop_elem(
            &prop, &builder, &mut alloc,
        )));
    }
    let next_rpr = match rpr_existing {
        Some(el) => el.with_children(sort_property_children("rPr", rpr_children)),
        None => builder.elem(
            alloc.next_id(),
            NodeKind::Generic,
            "rPr",
            Vec::new(),
            sort_property_children("rPr", rpr_children),
        ),
    };
    let mut next_rpr_def_children: Vec<OoxmlNode> = rpr_def_children
        .into_iter()
        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("rPr")))
        .collect();
    next_rpr_def_children.push(OoxmlNode::Element(next_rpr));
    let next_rpr_def = match rpr_def_existing {
        Some(el) => el.with_children(next_rpr_def_children),
        None => builder.elem(
            alloc.next_id(),
            NodeKind::Generic,
            "rPrDefault",
            Vec::new(),
            next_rpr_def_children,
        ),
    };
    let mut next_dd_children: Vec<OoxmlNode> = dd_children
        .into_iter()
        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("rPrDefault")))
        .collect();
    next_dd_children.insert(0, OoxmlNode::Element(next_rpr_def));
    let next_dd = match dd_existing {
        Some(el) => el.with_children(sort_property_children("docDefaults", next_dd_children)),
        None => builder.elem(
            alloc.next_id(),
            NodeKind::Generic,
            "docDefaults",
            Vec::new(),
            sort_property_children("docDefaults", next_dd_children),
        ),
    };
    let mut root_children: Vec<OoxmlNode> = part
        .root
        .children
        .iter()
        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("docDefaults")))
        .cloned()
        .collect();
    root_children.push(OoxmlNode::Element(next_dd));
    let updated_part = OoxmlPart {
        part_id: part.part_id.clone(),
        content_type: part.content_type.clone(),
        root: part.root.with_children(sort_styles_root_children(root_children)),
    };
    let dirty_id = updated_part.root.id;
    ensure_part(pkg, updated_part).map_err(map_store_err)?;

    let mut touched_parts = vec![styles_id];
    let rels_changed = pkg.part(&rels_id).is_some_and(|p| {
        prev_rels_root
            .as_ref()
            .is_none_or(|pr| !Arc::ptr_eq(pr, &p.root))
    });
    if rels_changed {
        push_unique_part(&mut touched_parts, rels_id);
    }
    Ok(StyleOpSummary {
        dirty_nodes: vec![dirty_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

fn ensure_styles_part_for_list_link(
    pkg: &mut OoxmlPackage,
) -> Result<(PartId, Vec<PartId>), StoreRejection> {
    let main_id = pkg.main_part_id().clone();
    let rels_id = rels_part_for(Some(&main_id)).map_err(map_store_err)?;
    let prev_rels_root = pkg.part(&rels_id).map(|p| Arc::clone(&p.root));
    let styles_id = ensure_styles_part(pkg).map_err(map_store_err)?;
    let mut touched = vec![styles_id.clone()];
    let rels_changed = pkg.part(&rels_id).is_some_and(|p| {
        prev_rels_root
            .as_ref()
            .is_none_or(|pr| !Arc::ptr_eq(pr, &p.root))
    });
    if rels_changed {
        push_unique_part(&mut touched, rels_id);
    }
    Ok((styles_id, touched))
}

fn upsert_ppr_num_pr_children(
    existing_ppr: Option<&Arc<OoxmlElement>>,
    ilvl: u8,
    num_id: &str,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let prior: Vec<OoxmlNode> = existing_ppr
        .map(|p| {
            p.children
                .iter()
                .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("numPr")))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    let mut next_ppr = prior;
    next_ppr.push(OoxmlNode::Element(build_num_pr(
        ilvl, num_id, builder, alloc,
    )));
    let sorted_ppr = sort_property_children("pPr", next_ppr);
    match existing_ppr {
        Some(prev) => prev.with_children(sorted_ppr),
        None => builder.elem(
            alloc.alloc(),
            NodeKind::ParagraphProperties,
            "pPr",
            Vec::new(),
            sorted_ppr,
        ),
    }
}

fn update_style_element_num_pr(
    style_elem: &Arc<OoxmlElement>,
    ilvl: u8,
    num_id: &str,
    new_name: Option<&str>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let existing_ppr = find_wml_child(style_elem, "pPr");
    let next_ppr = upsert_ppr_num_pr_children(existing_ppr, ilvl, num_id, builder, alloc);
    let mut next_children: Vec<OoxmlNode> = style_elem
        .children
        .iter()
        .filter(|n| {
            n.as_element()
                .is_none_or(|e| !e.is_wml("pPr") && !(new_name.is_some() && e.is_wml("name")))
        })
        .cloned()
        .collect();
    if let Some(name) = new_name {
        next_children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "name",
            vec![builder.attr("val", name)],
            Vec::new(),
        )));
    }
    next_children.push(OoxmlNode::Element(next_ppr));
    let sorted = sort_property_children("style", next_children);
    style_elem.with_children(sorted)
}

fn build_new_linked_paragraph_style(
    style_id: &str,
    ilvl: u8,
    num_id: &str,
    has_normal: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let display_name = style_id
        .strip_prefix("Heading")
        .and_then(|s| s.parse::<u8>().ok())
        .filter(|&n| (1..=9).contains(&n))
        .map_or_else(|| style_id.to_owned(), |n| format!("heading {n}"));
    let mut style_children = vec![OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "name",
        vec![builder.attr("val", display_name)],
        Vec::new(),
    ))];
    if has_normal {
        style_children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "basedOn",
            vec![builder.attr("val", "Normal")],
            Vec::new(),
        )));
        style_children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "next",
            vec![builder.attr("val", "Normal")],
            Vec::new(),
        )));
    }
    style_children.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "qFormat",
        Vec::new(),
        Vec::new(),
    )));
    let mut ppr_children = vec![OoxmlNode::Element(build_num_pr(
        ilvl, num_id, builder, alloc,
    ))];
    if style_id.starts_with("Heading") {
        ppr_children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "outlineLvl",
            vec![builder.attr("val", ilvl.to_string())],
            Vec::new(),
        )));
    }
    let sorted_ppr = sort_property_children("pPr", ppr_children);
    style_children.push(OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::ParagraphProperties,
        "pPr",
        Vec::new(),
        sorted_ppr,
    )));
    let sorted = sort_property_children("style", style_children);
    builder.generic_wml(
        alloc.alloc(),
        "style",
        vec![
            builder.attr("type", StyleKind::Paragraph.as_wml_str()),
            builder.attr("styleId", style_id),
        ],
        sorted,
    )
}

/// Creates or updates a named `<w:style w:type="numbering">` in `word/styles.xml` pointing to `num_id`.
pub(crate) fn upsert_numbering_style_link(
    pkg: &mut OoxmlPackage,
    style_id: &str,
    name: &str,
    num_id: &str,
) -> Result<Vec<PartId>, StoreRejection> {
    validate_ncname("style_id", style_id)?;
    validate_non_empty_xml("name", name)?;
    let (styles_id, touched) = ensure_styles_part_for_list_link(pkg)?;
    let part = pkg
        .part(&styles_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let mut alloc = NodeIdAllocator::from_part(&part);
    let builder = WmlBuilder::for_part(&part);

    let mut replaced = false;
    let mut next_children = Vec::with_capacity(part.root.children.len() + 1);
    for node in &part.root.children {
        if let Some(elem) = node.as_element()
            && elem.is_wml("style")
            && elem.wml_attr("styleId") == Some(style_id)
        {
            if style_kind_of(elem) != StyleKind::Numbering {
                return Err(StoreRejection::InvalidArgs(format!(
                    "style `{style_id}` already exists with non-numbering type"
                )));
            }
            let updated =
                update_style_element_num_pr(elem, 0, num_id, Some(name), &builder, &mut alloc);
            next_children.push(OoxmlNode::Element(updated));
            replaced = true;
        } else {
            next_children.push(node.clone());
        }
    }
    if !replaced {
        let num_pr = build_num_pr(0, num_id, &builder, &mut alloc);
        let ppr = builder.elem(
            alloc.alloc(),
            NodeKind::ParagraphProperties,
            "pPr",
            Vec::new(),
            vec![OoxmlNode::Element(num_pr)],
        );
        let style_children = sort_property_children(
            "style",
            vec![
                OoxmlNode::Element(builder.generic_wml(
                    alloc.alloc(),
                    "name",
                    vec![builder.attr("val", name)],
                    Vec::new(),
                )),
                OoxmlNode::Element(builder.generic_wml(
                    alloc.alloc(),
                    "qFormat",
                    Vec::new(),
                    Vec::new(),
                )),
                OoxmlNode::Element(ppr),
            ],
        );
        let style_elem = builder.generic_wml(
            alloc.alloc(),
            "style",
            vec![
                builder.attr("type", StyleKind::Numbering.as_wml_str()),
                builder.attr("styleId", style_id),
            ],
            style_children,
        );
        next_children.push(OoxmlNode::Element(style_elem));
    }
    let sorted = sort_styles_root_children(next_children);
    let updated_part = OoxmlPart {
        part_id: part.part_id.clone(),
        content_type: part.content_type.clone(),
        root: part.root.with_children(sorted),
    };
    ensure_part(pkg, updated_part).map_err(map_store_err)?;
    Ok(touched)
}

/// Links each `(style_id, ilvl)` paragraph style in `word/styles.xml` to `(num_id, ilvl)`.
pub(crate) fn upsert_paragraph_style_num_links(
    pkg: &mut OoxmlPackage,
    links: &[(String, u8)],
    num_id: &str,
) -> Result<Vec<PartId>, StoreRejection> {
    if links.is_empty() {
        return Ok(Vec::new());
    }
    let (styles_id, touched) = ensure_styles_part_for_list_link(pkg)?;
    let part = pkg
        .part(&styles_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let mut alloc = NodeIdAllocator::from_part(&part);
    let builder = WmlBuilder::for_part(&part);
    let has_normal = find_style_elem(&part, "Normal").is_some();

    let mut link_map: std::collections::BTreeMap<&str, u8> = std::collections::BTreeMap::new();
    for (style_id, ilvl) in links {
        if link_map.insert(style_id.as_str(), *ilvl).is_some() {
            return Err(StoreRejection::InvalidArgs(format!(
                "duplicate linked_style_id `{style_id}` in multilevel list"
            )));
        }
    }

    let mut seen = BTreeSet::new();
    let mut next_children = Vec::with_capacity(part.root.children.len() + links.len());
    for node in &part.root.children {
        if let Some(elem) = node.as_element()
            && elem.is_wml("style")
            && let Some(sid) = elem.wml_attr("styleId")
            && let Some(&ilvl) = link_map.get(sid)
        {
            if style_kind_of(elem) != StyleKind::Paragraph {
                return Err(StoreRejection::InvalidArgs(format!(
                    "linked style `{sid}` must be a paragraph style"
                )));
            }
            seen.insert(sid);
            let updated =
                update_style_element_num_pr(elem, ilvl, num_id, None, &builder, &mut alloc);
            next_children.push(OoxmlNode::Element(updated));
        } else {
            next_children.push(node.clone());
        }
    }
    for (style_id, ilvl) in links {
        if !seen.contains(style_id.as_str()) {
            next_children.push(OoxmlNode::Element(build_new_linked_paragraph_style(
                style_id, *ilvl, num_id, has_normal, &builder, &mut alloc,
            )));
        }
    }
    let sorted = sort_styles_root_children(next_children);
    let updated_part = OoxmlPart {
        part_id: part.part_id.clone(),
        content_type: part.content_type.clone(),
        root: part.root.with_children(sorted),
    };
    ensure_part(pkg, updated_part).map_err(map_store_err)?;
    Ok(touched)
}

/// Resolves `(numId, ilvl)` inherited from a paragraph style's `basedOn` chain in `word/styles.xml`.
pub(crate) fn resolve_style_num_pr(pkg: &OoxmlPackage, style_id: &str) -> Option<(String, u8)> {
    let part = styles_part(pkg)?;
    let mut current = Some(style_id.to_owned());
    let mut visited = BTreeSet::new();
    let mut deepest_ilvl: Option<u8> = None;
    for _ in 0..MAX_CYCLE_CHECK_STEPS {
        let sid = current?;
        if !visited.insert(sid.clone()) {
            return None;
        }
        let elem = find_style_elem(part, &sid)?;
        if let Some(ppr) = find_wml_child(elem, "pPr")
            && let Some(num_pr) = find_wml_child(ppr, "numPr")
        {
            let ilvl = find_wml_child(num_pr, "ilvl")
                .and_then(|e| e.wml_attr("val"))
                .and_then(|v| v.parse::<u8>().ok())
                .filter(|&v| v <= 8);
            if deepest_ilvl.is_none() {
                deepest_ilvl = ilvl;
            }
            if let Some(num_id) = find_wml_child(num_pr, "numId").and_then(|e| e.wml_attr("val")) {
                if num_id == "0" {
                    return None;
                }
                return Some((num_id.to_owned(), deepest_ilvl.unwrap_or(0)));
            }
        }
        current = find_wml_child(elem, "basedOn")
            .and_then(|e| e.wml_attr("val"))
            .map(str::to_owned);
    }
    None
}

const MAX_LATENT_STYLE_EXCEPTIONS: usize = 4_096;

fn build_latent_exception_elem(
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

fn build_latent_styles_elem(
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

fn write_latent_styles_tracked(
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

fn upsert_latent_style_exception_tracked(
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

#[cfg(test)]
mod tests;
