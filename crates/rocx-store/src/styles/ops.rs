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
    /// None preserves existing typography extensions.
    #[serde(default)]
    pub typography: Option<crate::StyleTypography>,
    /// `None` keeps existing `<w:pBdr>`; `Some(edges)` replaces it (empty removes `<w:pBdr>`).
    pub p_borders: Option<Vec<BorderEdgeWrite>>,
    /// `None` keeps existing `<w:tabs>`; `Some(stops)` replaces it (empty removes `<w:tabs>`).
    pub p_tabs: Option<Vec<TabStopWrite>>,
    /// `None` keeps existing `<w:numPr>`; `Some(None)` removes it; `Some(Some(n))` replaces it.
    pub p_num_pr: Option<Option<StyleNumPr>>,
    /// `None` preserves existing `<rocx:redact/>`; `Some(None)` removes it; `Some(Some(b))` sets it.
    #[serde(default)]
    pub redact: Option<Option<bool>>,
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

mod style_element_def;
use self::style_element_def::{
    apply_create_style, build_simple_prop_elem, clear_default_for_kind, find_style_elem,
    map_store_err, push_unique_part, set_or_clear_shd_child, set_or_clear_wml_flag_child,
    set_or_clear_wml_val_child, sort_styles_root_children, style_kind_of, update_simple_container,
    validate_simple_properties,
};

mod style;
use self::style::{
    apply_delete_style, apply_modify_style, apply_ppr_patch_to_style, apply_rename_style,
    apply_rpr_patch_to_container, apply_tbl_pr_patch, apply_tc_pr_patch, apply_tr_pr_patch,
    replace_style_in_part, validate_style_num_pr, validate_table_style_patch,
};

mod doc_defaults_language;
use self::doc_defaults_language::{
    apply_imported_styles, apply_modify_table_style, apply_set_doc_defaults_language,
    apply_set_style_shortcut, build_source_style_index, collect_import_closure,
    ensure_styles_part_for_list_link, merge_needed_root_bindings,
};
pub(crate) use self::doc_defaults_language::{
    resolve_style_num_pr, upsert_numbering_style_link, upsert_paragraph_style_num_links,
};

mod latent;
pub use self::latent::{
    remove_latent_style_exception, upsert_latent_style_exception, write_latent_styles,
};
use self::latent::{upsert_latent_style_exception_tracked, write_latent_styles_tracked};

struct StylePPrPatchRef<'a> {
    p_pr: Option<&'a [OoxmlProperty]>,
    p_borders: Option<&'a [BorderEdgeWrite]>,
    p_tabs: Option<&'a [TabStopWrite]>,
    p_num_pr: Option<Option<&'a StyleNumPr>>,
    redact: Option<Option<bool>>,
    rocx_prefix: &'a str,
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

const MAX_LATENT_STYLE_EXCEPTIONS: usize = 4_096;

#[cfg(test)]
mod tests;
