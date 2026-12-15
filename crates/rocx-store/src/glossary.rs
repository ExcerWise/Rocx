//! OOXML WordprocessingML Glossary / Building Blocks (`word/glossary/document.xml`).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rocx_contracts::{NodeId, PartId};
use serde::{Deserialize, Serialize};

use crate::errors::{StoreError, StoreRejection};
use crate::namespaces::{PrefixTag, XmlNamespace};
use crate::opc::{
    CONTENT_TYPE_GLOSSARY_DOCUMENT, REL_TYPE_GLOSSARY_DOCUMENT, REL_TYPE_STYLES, TargetMode,
};
use crate::opc_names::part_name_key;
use crate::ops::section::find_body;
use crate::ops::table::is_valid_block_container;
use crate::ops::text::validate_inline_plain_text;
use crate::ops::{
    WmlBuilder, clone_subtree_fresh_ids, commit_part_to_package, find_element_indexed,
    replace_element_in_part, validate_non_empty_xml,
};
use crate::package::OoxmlPackage;
use crate::package_edit::{add_relationship, ensure_part, validate_package_invariants};
use crate::styles::{get_style, import_styles_from_template};
use crate::tree::{
    ElementMeta, NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPart,
    PartIndex,
};
use crate::xml::NamespaceBinding;

/// Maximum number of `<w:docPart>` entries allowed in `word/glossary/document.xml`.
pub const MAX_GLOSSARY_DOC_PARTS: usize = 2_000;
const MAX_GLOSSARY_WALK_DEPTH: usize = 128;

/// Metadata summary of a `<w:docPart>` Building Block entry in `word/glossary/document.xml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocPartEntry {
    /// Building block name (`<w:docPartPr>/<w:name w:val="..."/>`).
    pub name: String,
    /// Gallery classification (`<w:category>/<w:gallery w:val="..."/>`).
    pub gallery: Option<String>,
    /// Category name (`<w:category>/<w:name w:val="..."/>`).
    pub category: Option<String>,
    /// Associated style identifier (`<w:style w:val="..."/>`).
    pub style_id: Option<String>,
    /// Human-readable description (`<w:description w:val="..."/>`).
    pub description: Option<String>,
    /// Optional GUID (`<w:guid w:val="..."/>`).
    pub guid: Option<String>,
    /// Building block types (`<w:types>/<w:type w:val="..."/>`).
    pub types: Vec<String>,
    /// Insertion behaviors (`<w:behaviors>/<w:behavior w:val="..."/>`).
    pub behaviors: Vec<String>,
    /// Number of top-level block nodes inside `<w:docPartBody>`.
    pub block_count: usize,
}

/// Authoring specification used by [`upsert_glossary_doc_part`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocPartSpec {
    /// Building block name (`<w:name w:val="..."/>`).
    pub name: String,
    /// Optional gallery (`<w:category>/<w:gallery w:val="..."/>`).
    pub gallery: Option<String>,
    /// Optional category (`<w:category>/<w:name w:val="..."/>`).
    pub category: Option<String>,
    /// Optional associated style ID (`<w:style w:val="..."/>`).
    pub style_id: Option<String>,
    /// Optional description (`<w:description w:val="..."/>`).
    pub description: Option<String>,
    /// Optional GUID (`<w:guid w:val="..."/>`).
    pub guid: Option<String>,
    /// Building block types (`<w:types>/<w:type w:val="..."/>`).
    pub types: Vec<String>,
    /// Insertion behaviors (`<w:behaviors>/<w:behavior w:val="..."/>`).
    pub behaviors: Vec<String>,
    /// Top-level block elements (`w:p`, `w:tbl`, `w:sdt`) placed in `<w:docPartBody>`.
    pub blocks: Vec<Arc<OoxmlElement>>,
}

fn map_store_err(err: StoreError) -> StoreRejection {
    match err {
        StoreError::TreeInvariant { code, .. } => StoreRejection::TreeInvariant(code),
        StoreError::PackageInvariant { code, .. } => StoreRejection::PackageInvariant(code),
        other => StoreRejection::InvalidOperation(other.to_string()),
    }
}

/// Resolves the package's glossary document part (`word/glossary/document.xml`), if present.
#[must_use]
pub fn find_glossary_part_id(pkg: &OoxmlPackage) -> Option<PartId> {
    let main_id = pkg.main_part_id();
    if let Some(rel) = pkg
        .relationships()
        .find_by_type(Some(main_id), REL_TYPE_GLOSSARY_DOCUMENT)
        && rel.target_mode == TargetMode::Internal
        && let Some(target) = &rel.resolved_target
        && pkg.part(target).is_some()
    {
        return Some(target.clone());
    }
    let fallback = PartId::new("word/glossary/document.xml").ok()?;
    pkg.part(&fallback).map(|_| fallback)
}

fn parse_doc_part_entry(doc_part: &OoxmlElement) -> Option<DocPartEntry> {
    let pr = doc_part
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("docPartPr"))?;
    let name = pr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("name"))
        .and_then(|e| e.wml_attr("val"))?
        .to_owned();
    let style_id = pr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("style"))
        .and_then(|e| e.wml_attr("val"))
        .map(str::to_owned);
    let cat_el = pr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("category"));
    let category = cat_el
        .and_then(|c| {
            c.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("name"))
        })
        .and_then(|e| e.wml_attr("val"))
        .map(str::to_owned);
    let gallery = cat_el
        .and_then(|c| {
            c.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("gallery"))
        })
        .and_then(|e| e.wml_attr("val"))
        .map(str::to_owned);
    let description = pr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("description"))
        .and_then(|e| e.wml_attr("val"))
        .map(str::to_owned);
    let guid = pr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("guid"))
        .and_then(|e| e.wml_attr("val"))
        .map(str::to_owned);
    let types = pr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("types"))
        .map(|t| {
            t.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|c| c.is_wml("type"))
                .filter_map(|c| c.wml_attr("val").map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    let behaviors = pr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("behaviors"))
        .map(|b| {
            b.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|c| c.is_wml("behavior"))
                .filter_map(|c| c.wml_attr("val").map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    let block_count = doc_part
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("docPartBody"))
        .map_or(0, |b| {
            b.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|e| !e.is_wml("sectPr"))
                .count()
        });
    Some(DocPartEntry {
        name,
        gallery,
        category,
        style_id,
        description,
        guid,
        types,
        behaviors,
        block_count,
    })
}

/// Lists all `<w:docPart>` entries defined in `word/glossary/document.xml`.
#[must_use]
pub fn list_glossary_doc_parts(pkg: &OoxmlPackage) -> Vec<DocPartEntry> {
    let Some(glossary_id) = find_glossary_part_id(pkg) else {
        return Vec::new();
    };
    let Some(part) = pkg.part(&glossary_id) else {
        return Vec::new();
    };
    let Some(doc_parts) = part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("docParts"))
    else {
        return Vec::new();
    };
    doc_parts
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("docPart"))
        .filter_map(|e| parse_doc_part_entry(e))
        .collect()
}

fn collect_rels_ids_and_styles(
    elem: &OoxmlElement,
    depth: usize,
    rids: &mut BTreeSet<String>,
    styles: &mut BTreeSet<String>,
) {
    if depth > MAX_GLOSSARY_WALK_DEPTH {
        return;
    }
    for attr in &elem.attributes {
        if attr.namespace == XmlNamespace::Rels && !attr.value.is_empty() {
            rids.insert(attr.value.as_ref().to_owned());
        }
    }
    if elem.namespace == XmlNamespace::Wml
        && matches!(elem.local_name.as_ref(), "pStyle" | "rStyle" | "tblStyle")
        && let Some(sid) = elem.wml_attr("val")
        && !sid.is_empty()
    {
        styles.insert(sid.to_owned());
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element() {
            collect_rels_ids_and_styles(ce, depth + 1, rids, styles);
        }
    }
}

fn rewrite_rel_ids(
    elem: &Arc<OoxmlElement>,
    rid_map: &BTreeMap<String, String>,
    depth: usize,
) -> Arc<OoxmlElement> {
    if depth > MAX_GLOSSARY_WALK_DEPTH || rid_map.is_empty() {
        return Arc::clone(elem);
    }
    let mut attrs_changed = false;
    let next_attrs: Vec<OoxmlAttribute> = elem
        .attributes
        .iter()
        .map(|a| {
            if a.namespace == XmlNamespace::Rels
                && let Some(mapped) = rid_map.get(a.value.as_ref())
            {
                attrs_changed = true;
                OoxmlAttribute::new(
                    a.namespace.clone(),
                    a.local_name.as_ref(),
                    a.prefix.clone(),
                    mapped.as_str(),
                )
            } else {
                a.clone()
            }
        })
        .collect();
    let mut children_changed = false;
    let next_children: Vec<OoxmlNode> = elem
        .children
        .iter()
        .map(|c| match c {
            OoxmlNode::Element(ce) => {
                let updated = rewrite_rel_ids(ce, rid_map, depth + 1);
                if !Arc::ptr_eq(&updated, ce) {
                    children_changed = true;
                }
                OoxmlNode::Element(updated)
            }
            OoxmlNode::Text(_) => c.clone(),
        })
        .collect();
    if attrs_changed && children_changed {
        elem.with_attributes(next_attrs).with_children(next_children)
    } else if attrs_changed {
        elem.with_attributes(next_attrs)
    } else if children_changed {
        elem.with_children(next_children)
    } else {
        Arc::clone(elem)
    }
}

fn compute_relative_target(from_part: &PartId, target_part: &PartId) -> String {
    let from_segs: Vec<&str> = from_part.as_str().split('/').collect();
    let target_segs: Vec<&str> = target_part.as_str().split('/').collect();
    let from_dir = &from_segs[..from_segs.len().saturating_sub(1)];
    let target_dir = &target_segs[..target_segs.len().saturating_sub(1)];
    let mut common = 0usize;
    while common < from_dir.len()
        && common < target_dir.len()
        && from_dir[common].eq_ignore_ascii_case(target_dir[common])
    {
        common += 1;
    }
    let mut rel_parts = vec![".."; from_dir.len().saturating_sub(common)];
    for seg in &target_segs[common..] {
        rel_parts.push(*seg);
    }
    rel_parts.join("/")
}

fn remap_glossary_relationships(
    pkg: &mut OoxmlPackage,
    glossary_id: &PartId,
    target_part_id: &PartId,
    blocks: &[Arc<OoxmlElement>],
    doc_part_style: Option<&str>,
) -> Result<BTreeMap<String, String>, StoreRejection> {
    let mut needed_rids = BTreeSet::new();
    let mut needed_styles = BTreeSet::new();
    for b in blocks {
        collect_rels_ids_and_styles(b, 0, &mut needed_rids, &mut needed_styles);
    }
    if let Some(st) = doc_part_style.filter(|s| !s.is_empty()) {
        needed_styles.insert(st.to_owned());
    }

    let glossary_styles_target = pkg
        .relationships()
        .find_by_type(Some(glossary_id), REL_TYPE_STYLES)
        .filter(|r| r.target_mode == TargetMode::Internal)
        .and_then(|r| r.resolved_target.clone());
    if let Some(gs_id) = glossary_styles_target
        && let Some(gs_part) = pkg.part(&gs_id).cloned()
    {
        let missing: Vec<String> = needed_styles
            .into_iter()
            .filter(|sid| get_style(pkg, sid).is_none())
            .collect();
        if !missing.is_empty() {
            let mut src_pkg = pkg.clone();
            let styles_id = crate::package_edit::styles_part_id(pkg)
                .unwrap_or_else(|| PartId::new("word/styles.xml").expect("valid constant PartId"));
            let renamed = OoxmlPart {
                part_id: styles_id,
                content_type: gs_part.content_type.clone(),
                root: gs_part.root,
            };
            ensure_part(&mut src_pkg, renamed).map_err(map_store_err)?;
            import_styles_from_template(pkg, &src_pkg, Some(&missing), false, false)?;
        }
    }

    let mut rid_map = BTreeMap::new();
    let source_rels: Vec<_> = pkg
        .relationships()
        .for_owner(Some(glossary_id))
        .iter()
        .filter(|r| needed_rids.contains(&r.id))
        .cloned()
        .collect();
    for rel in source_rels {
        let new_rid = match rel.target_mode {
            TargetMode::External => add_relationship(
                pkg,
                Some(target_part_id),
                &rel.rel_type,
                &rel.raw_target,
                TargetMode::External,
            )
            .map_err(map_store_err)?,
            TargetMode::Internal => {
                let target_rel_str = if let Some(resolved) = &rel.resolved_target {
                    compute_relative_target(target_part_id, resolved)
                } else {
                    rel.raw_target.clone()
                };
                add_relationship(
                    pkg,
                    Some(target_part_id),
                    &rel.rel_type,
                    &target_rel_str,
                    TargetMode::Internal,
                )
                .map_err(map_store_err)?
            }
        };
        rid_map.insert(rel.id, new_rid);
    }
    Ok(rid_map)
}

fn find_matching_doc_part<'a>(
    glossary_part: &'a OoxmlPart,
    name: &str,
    gallery: Option<&str>,
) -> Option<&'a Arc<OoxmlElement>> {
    let doc_parts = glossary_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("docParts"))?;
    doc_parts
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("docPart"))
        .find(|dp| {
            let Some(entry) = parse_doc_part_entry(dp) else {
                return false;
            };
            entry.name == name && gallery.is_none_or(|g| entry.gallery.as_deref() == Some(g))
        })
}

/// Inserts a Building Block (`<w:docPart>`) from `word/glossary/document.xml` into `pkg`'s main document,
/// remapping glossary styles and relationships into `word/_rels/document.xml.rels`.
pub fn insert_glossary_doc_part(
    pkg: &mut OoxmlPackage,
    name: &str,
    gallery: Option<&str>,
    anchor_block_id: Option<NodeId>,
    insert_after: bool,
) -> Result<Vec<NodeId>, StoreRejection> {
    validate_non_empty_xml("glossary docPart name", name)?;
    let glossary_id = find_glossary_part_id(pkg).ok_or(StoreRejection::NodeNotFound)?;
    let glossary_part = pkg
        .part(&glossary_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let doc_part = find_matching_doc_part(&glossary_part, name, gallery)
        .ok_or(StoreRejection::NodeNotFound)?;
    let body_el = doc_part
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("docPartBody"))
        .ok_or(StoreRejection::NodeNotFound)?;
    let src_blocks: Vec<Arc<OoxmlElement>> = body_el
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| !e.is_wml("sectPr"))
        .cloned()
        .collect();
    if src_blocks.is_empty() {
        return Err(StoreRejection::InvalidOperation(
            "glossary docPartBody contains no insertable blocks".to_owned(),
        ));
    }

    let main_id = pkg.main_part_id().clone();
    let doc_part_style = parse_doc_part_entry(doc_part).and_then(|e| e.style_id);
    let rid_map = remap_glossary_relationships(
        pkg,
        &glossary_id,
        &main_id,
        &src_blocks,
        doc_part_style.as_deref(),
    )?;
    let main_part = pkg.main_part().clone();
    let mut index = PartIndex::build(&main_part);
    let mut alloc = NodeIdAllocator::from_part(&main_part);

    let (parent_id, insert_idx) = if let Some(aid) = anchor_block_id {
        let loc = index.location(aid).ok_or(StoreRejection::NodeNotFound)?;
        let pid = loc.parent.ok_or(StoreRejection::NodeNotFound)?;
        let parent = find_element_indexed(&main_part, &index, pid)
            .ok_or(StoreRejection::NodeNotFound)?;
        if !is_valid_block_container(parent) {
            return Err(StoreRejection::InvalidOperation(
                "glossary insertion anchor must reside in a valid block container".to_owned(),
            ));
        }
        (pid, loc.child_index + usize::from(insert_after))
    } else {
        let body = find_body(&main_part)?;
        let pos = body
            .children
            .iter()
            .position(|c| c.as_element().is_some_and(|e| e.is_wml("sectPr")))
            .unwrap_or(body.children.len());
        (body.id, pos)
    };

    let parent = find_element_indexed(&main_part, &index, parent_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let mut inserted_ids = Vec::with_capacity(src_blocks.len());
    let mut new_nodes = Vec::with_capacity(src_blocks.len());
    for blk in &src_blocks {
        let remapped = rewrite_rel_ids(blk, &rid_map, 0);
        let cloned = clone_subtree_fresh_ids(&remapped, &mut alloc);
        inserted_ids.push(cloned.id);
        new_nodes.push(OoxmlNode::Element(cloned));
    }

    let mut next_children = parent.children.to_vec();
    next_children.splice(insert_idx..insert_idx, new_nodes);
    let updated_main =
        replace_element_in_part(&main_part, &index, parent_id, parent.with_children(next_children))?;
    commit_part_to_package(pkg, &mut index, updated_main);
    validate_package_invariants(pkg).map_err(map_store_err)?;
    Ok(inserted_ids)
}

fn build_doc_part_pr(
    spec: &DocPartSpec,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut pr_ch = vec![OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "name",
        vec![builder.attr("val", spec.name.as_str())],
        Vec::new(),
    ))];
    if let Some(style_id) = spec.style_id.as_deref() {
        pr_ch.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "style",
            vec![builder.attr("val", style_id)],
            Vec::new(),
        )));
    }
    if spec.category.is_some() || spec.gallery.is_some() {
        let mut cat_ch = Vec::new();
        if let Some(cat) = spec.category.as_deref() {
            cat_ch.push(OoxmlNode::Element(builder.generic_wml(
                alloc.alloc(),
                "name",
                vec![builder.attr("val", cat)],
                Vec::new(),
            )));
        }
        if let Some(gal) = spec.gallery.as_deref() {
            cat_ch.push(OoxmlNode::Element(builder.generic_wml(
                alloc.alloc(),
                "gallery",
                vec![builder.attr("val", gal)],
                Vec::new(),
            )));
        }
        pr_ch.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "category",
            Vec::new(),
            cat_ch,
        )));
    }
    if !spec.types.is_empty() {
        let type_nodes = spec
            .types
            .iter()
            .map(|t| {
                OoxmlNode::Element(builder.generic_wml(
                    alloc.alloc(),
                    "type",
                    vec![builder.attr("val", t.as_str())],
                    Vec::new(),
                ))
            })
            .collect();
        pr_ch.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "types",
            Vec::new(),
            type_nodes,
        )));
    }
    if !spec.behaviors.is_empty() {
        let beh_nodes = spec
            .behaviors
            .iter()
            .map(|b| {
                OoxmlNode::Element(builder.generic_wml(
                    alloc.alloc(),
                    "behavior",
                    vec![builder.attr("val", b.as_str())],
                    Vec::new(),
                ))
            })
            .collect();
        pr_ch.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "behaviors",
            Vec::new(),
            beh_nodes,
        )));
    }
    if let Some(desc) = spec.description.as_deref() {
        pr_ch.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "description",
            vec![builder.attr("val", desc)],
            Vec::new(),
        )));
    }
    if let Some(guid) = spec.guid.as_deref() {
        pr_ch.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "guid",
            vec![builder.attr("val", guid)],
            Vec::new(),
        )));
    }
    builder.generic_wml(alloc.alloc(), "docPartPr", Vec::new(), pr_ch)
}

fn validate_doc_part_token(label: &str, value: &str) -> Result<(), StoreRejection> {
    validate_non_empty_xml(label, value)?;
    validate_inline_plain_text(label, value)?;
    if value.trim().is_empty() {
        return Err(StoreRejection::InvalidArgs(format!(
            "{label} must not be whitespace-only"
        )));
    }
    Ok(())
}

fn validate_doc_part_spec(spec: &DocPartSpec) -> Result<(), StoreRejection> {
    validate_non_empty_xml("glossary docPart name", &spec.name)?;
    validate_inline_plain_text("glossary docPart name", &spec.name)?;
    if let Some(g) = spec.gallery.as_deref() {
        validate_non_empty_xml("glossary gallery", g)?;
        validate_inline_plain_text("glossary gallery", g)?;
    }
    if let Some(c) = spec.category.as_deref() {
        validate_non_empty_xml("glossary category", c)?;
        validate_inline_plain_text("glossary category", c)?;
    }
    if let Some(d) = spec.description.as_deref() {
        validate_inline_plain_text("glossary description", d)?;
    }
    if let Some(sid) = spec.style_id.as_deref() {
        validate_doc_part_token("glossary style_id", sid)?;
    }
    if let Some(guid) = spec.guid.as_deref() {
        validate_doc_part_token("glossary guid", guid)?;
    }
    for ty in &spec.types {
        validate_doc_part_token("glossary type", ty)?;
    }
    for beh in &spec.behaviors {
        validate_doc_part_token("glossary behavior", beh)?;
    }
    if spec.blocks.is_empty() {
        return Err(StoreRejection::InvalidArgs(
            "glossary docPart requires at least one block element".to_owned(),
        ));
    }
    Ok(())
}

/// Creates or updates a `<w:docPart>` entry in `word/glossary/document.xml`, wiring OPC relationships and content types.
pub fn upsert_glossary_doc_part(
    pkg: &mut OoxmlPackage,
    spec: &DocPartSpec,
) -> Result<PartId, StoreRejection> {
    validate_doc_part_spec(spec)?;
    let glossary_id = find_glossary_part_id(pkg).unwrap_or_else(|| {
        PartId::new("word/glossary/document.xml").expect("valid static glossary part id")
    });
    let main_id = pkg.main_part_id().clone();
    let has_rel = pkg
        .relationships()
        .find_by_type(Some(&main_id), REL_TYPE_GLOSSARY_DOCUMENT)
        .is_some_and(|r| {
            r.resolved_target
                .as_ref()
                .is_some_and(|t| part_name_key(t.as_str()) == part_name_key(glossary_id.as_str()))
        });

    let existing = pkg.part(&glossary_id).cloned();
    let mut alloc = existing
        .as_ref()
        .map_or_else(NodeIdAllocator::new, NodeIdAllocator::from_part);
    let root_base = if let Some(part) = &existing {
        let mut bindings = part.root.namespace_bindings().to_vec();
        if !bindings.iter().any(|b| b.prefix == "r") {
            bindings.push(NamespaceBinding {
                prefix: "r".to_owned(),
                namespace: XmlNamespace::Rels,
            });
            let custom_prefix = part.root.meta.as_deref().and_then(|m| m.custom_prefix.clone());
            Arc::new(OoxmlElement {
                id: part.root.id,
                kind: part.root.kind,
                prefix_tag: part.root.prefix_tag,
                namespace: part.root.namespace.clone(),
                local_name: Arc::clone(&part.root.local_name),
                meta: ElementMeta::from_parts(custom_prefix, Arc::from(bindings)),
                attributes: part.root.attributes.clone(),
                children: part.root.children.clone(),
            })
        } else {
            Arc::clone(&part.root)
        }
    } else {
        Arc::new(OoxmlElement {
            id: alloc.alloc(),
            kind: NodeKind::Generic,
            prefix_tag: PrefixTag::W,
            namespace: XmlNamespace::Wml,
            local_name: Arc::from("glossaryDocument"),
            meta: ElementMeta::from_parts(
                None,
                Arc::from([
                    NamespaceBinding {
                        prefix: "w".to_owned(),
                        namespace: XmlNamespace::Wml,
                    },
                    NamespaceBinding {
                        prefix: "r".to_owned(),
                        namespace: XmlNamespace::Rels,
                    },
                ]),
            ),
            attributes: Box::new([]),
            children: Box::new([]),
        })
    };
    let builder = WmlBuilder::for_bindings(root_base.namespace_bindings());
    let pr_elem = build_doc_part_pr(spec, &builder, &mut alloc);
    let body_nodes: Vec<OoxmlNode> = spec
        .blocks
        .iter()
        .map(|b| OoxmlNode::Element(clone_subtree_fresh_ids(b, &mut alloc)))
        .collect();
    let body_elem = builder.generic_wml(alloc.alloc(), "docPartBody", Vec::new(), body_nodes);
    let new_doc_part = builder.generic_wml(
        alloc.alloc(),
        "docPart",
        Vec::new(),
        vec![OoxmlNode::Element(pr_elem), OoxmlNode::Element(body_elem)],
    );

    let existing_doc_parts_el = root_base
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("docParts"))
        .cloned();
    let mut dp_children: Vec<OoxmlNode> = existing_doc_parts_el
        .as_ref()
        .map(|el| {
            el.children
                .iter()
                .filter(|c| {
                    c.as_element()
                        .and_then(|e| parse_doc_part_entry(e))
                        .is_none_or(|e| {
                            !(e.name == spec.name
                                && e.gallery.as_deref() == spec.gallery.as_deref())
                        })
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    if dp_children.len() >= MAX_GLOSSARY_DOC_PARTS {
        return Err(StoreRejection::InvalidArgs(format!(
            "glossary docPart entries exceed {MAX_GLOSSARY_DOC_PARTS}"
        )));
    }
    dp_children.push(OoxmlNode::Element(new_doc_part));
    let next_doc_parts = match existing_doc_parts_el {
        Some(el) => el.with_children(dp_children),
        None => builder.generic_wml(alloc.alloc(), "docParts", Vec::new(), dp_children),
    };
    let mut root_children: Vec<OoxmlNode> = root_base
        .children
        .iter()
        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("docParts")))
        .cloned()
        .collect();
    root_children.push(OoxmlNode::Element(next_doc_parts));

    ensure_part(
        pkg,
        OoxmlPart {
            part_id: glossary_id.clone(),
            content_type: CONTENT_TYPE_GLOSSARY_DOCUMENT.to_owned(),
            root: root_base.with_children(root_children),
        },
    )
    .map_err(map_store_err)?;

    if !has_rel {
        let rel_target = compute_relative_target(&main_id, &glossary_id);
        add_relationship(
            pkg,
            Some(&main_id),
            REL_TYPE_GLOSSARY_DOCUMENT,
            &rel_target,
            TargetMode::Internal,
        )
        .map_err(map_store_err)?;
    }
    validate_package_invariants(pkg).map_err(map_store_err)?;
    Ok(glossary_id)
}

#[cfg(test)]
mod tests {
    use rocx_contracts::{PartId, ResourceLimits};

    use super::{
        DocPartSpec, find_glossary_part_id, insert_glossary_doc_part, list_glossary_doc_parts,
        upsert_glossary_doc_part,
    };
    use crate::namespaces::{OPC_RELS_NS, WML_NS};
    use crate::opc::{CONTENT_TYPE_XML, REL_TYPE_HYPERLINK, REL_TYPE_IMAGE, TargetMode};
    use crate::ops::WmlBuilder;
    use crate::package::OoxmlPackage;
    use crate::package_edit::{add_relationship, ensure_raw_part, validate_package_invariants};
    use crate::revision_view::project_final_paragraph_text;
    use crate::tree::{NodeIdAllocator, NodeKind, OoxmlNode};

    #[test]
    fn glossary_upsert_list_insert_with_relationship_remapping_and_roundtrip() {
        let mut pkg = OoxmlPackage::new_blank();
        assert!(find_glossary_part_id(&pkg).is_none());
        assert!(list_glossary_doc_parts(&pkg).is_empty());

        let builder = WmlBuilder::for_part(pkg.main_part());
        let mut alloc = NodeIdAllocator::new();
        let p_style = builder.generic_wml(
            alloc.alloc(),
            "pStyle",
            vec![builder.attr("val", "Heading1")],
            Vec::new(),
        );
        let p_pr = builder.elem(
            alloc.alloc(),
            NodeKind::ParagraphProperties,
            "pPr",
            Vec::new(),
            vec![OoxmlNode::Element(p_style)],
        );
        let txt_run = builder.elem(
            alloc.alloc(),
            NodeKind::Run,
            "r",
            Vec::new(),
            vec![OoxmlNode::Element(
                builder.text_elem(&mut alloc, "Building Block Link"),
            )],
        );
        let link = builder.elem(
            alloc.alloc(),
            NodeKind::Hyperlink,
            "hyperlink",
            vec![crate::tree::OoxmlAttribute::new(
                crate::namespaces::XmlNamespace::Rels,
                "id",
                Some(std::sync::Arc::from("r")),
                "rId99".to_owned(),
            )],
            vec![OoxmlNode::Element(txt_run)],
        );
        let block = builder.elem(
            alloc.alloc(),
            NodeKind::Paragraph,
            "p",
            Vec::new(),
            vec![OoxmlNode::Element(p_pr), OoxmlNode::Element(link)],
        );

        let glossary_id = upsert_glossary_doc_part(
            &mut pkg,
            &DocPartSpec {
                name: "Disclaimer".to_owned(),
                gallery: Some("AutoText".to_owned()),
                category: Some("General".to_owned()),
                style_id: Some("Heading1".to_owned()),
                description: Some("Standard legal disclaimer".to_owned()),
                guid: Some("{11111111-2222-3333-4444-555555555555}".to_owned()),
                types: vec!["autoExp".to_owned()],
                behaviors: vec!["p".to_owned()],
                blocks: vec![block],
            },
        )
        .expect("upsert glossary docPart");

        // Attach external hyperlink relationship under word/glossary/_rels/document.xml.rels.
        let glossary_part = pkg.part(&glossary_id).unwrap().clone();
        let _ = OPC_RELS_NS;
        let _ = WML_NS;
        let _ = CONTENT_TYPE_XML;
        let _ = REL_TYPE_IMAGE;
        let _ = ensure_raw_part;
        let added_rid = add_relationship(
            &mut pkg,
            Some(&glossary_id),
            REL_TYPE_HYPERLINK,
            "https://example.com/disclaimer",
            TargetMode::External,
        )
        .expect("add glossary rel");
        // Rewrite rId99 in the stored docPart to match the minted glossary rel ID.
        let mut root_str = String::from_utf8(crate::serialize_ooxml_part(&glossary_part).unwrap()).unwrap();
        root_str = root_str.replace("rId99", &added_rid);
        let raw = crate::xml::read_xml_bounded(root_str.as_bytes(), &ResourceLimits::DEFAULT)
            .unwrap();
        let mut wc = crate::errors::WarningCollector::new(ResourceLimits::DEFAULT.max_warnings);
        let rebuilt = crate::tree::build_ooxml_part(
            glossary_id.clone(),
            glossary_part.content_type.clone(),
            &raw,
            &mut wc,
        )
        .unwrap();
        crate::package_edit::ensure_part(&mut pkg, rebuilt).unwrap();

        let entries = list_glossary_doc_parts(&pkg);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "Disclaimer");
        assert_eq!(entries[0].gallery.as_deref(), Some("AutoText"));
        assert_eq!(entries[0].block_count, 1);

        let inserted = insert_glossary_doc_part(&mut pkg, "Disclaimer", Some("AutoText"), None, true)
            .expect("insert building block");
        assert_eq!(inserted.len(), 1);

        let main_id = pkg.main_part_id().clone();
        assert!(
            pkg.relationships()
                .for_owner(Some(&main_id))
                .iter()
                .any(|r| r.rel_type == REL_TYPE_HYPERLINK
                    && r.raw_target == "https://example.com/disclaimer")
        );

        let before_el = crate::ops::find_element_in_part(pkg.main_part(), inserted[0])
            .expect("inserted paragraph before reload");
        assert_eq!(project_final_paragraph_text(before_el), "Building Block Link");

        validate_package_invariants(&pkg).expect("valid invariants");
        let bytes = pkg.to_bytes().expect("serialize");
        let (reloaded, _) =
            OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("reload");
        assert_eq!(list_glossary_doc_parts(&reloaded).len(), 1);
        let p_el = crate::ops::section::find_body(reloaded.main_part())
            .expect("body after reload")
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .rfind(|e| e.kind == NodeKind::Paragraph)
            .expect("inserted paragraph after reload");
        assert_eq!(project_final_paragraph_text(p_el), "Building Block Link");

        // Upserting with gallery: None must not overwrite an entry in gallery: Some("AutoText").
        upsert_glossary_doc_part(
            &mut pkg,
            &DocPartSpec {
                name: "Disclaimer".to_owned(),
                gallery: None,
                category: None,
                style_id: None,
                description: None,
                guid: None,
                types: Vec::new(),
                behaviors: Vec::new(),
                blocks: vec![builder.elem(
                    alloc.alloc(),
                    NodeKind::Paragraph,
                    "p",
                    Vec::new(),
                    vec![OoxmlNode::Element(builder.elem(
                        alloc.alloc(),
                        NodeKind::Run,
                        "r",
                        Vec::new(),
                        vec![OoxmlNode::Element(builder.text_elem(&mut alloc, "Default Gallery"))],
                    ))],
                )],
            },
        )
        .expect("upsert gallery=None entry with same name");
        let entries_after = list_glossary_doc_parts(&pkg);
        assert_eq!(entries_after.len(), 2);
        assert!(entries_after.iter().any(|e| e.gallery.as_deref() == Some("AutoText")));
        assert!(entries_after.iter().any(|e| e.gallery.is_none()));

        // Reject invalid whitespace/empty style_id cleanly.
        assert!(matches!(
            upsert_glossary_doc_part(
                &mut pkg,
                &DocPartSpec {
                    name: "Bad".to_owned(),
                    gallery: None,
                    category: None,
                    style_id: Some("   ".to_owned()),
                    description: None,
                    guid: None,
                    types: Vec::new(),
                    behaviors: Vec::new(),
                    blocks: vec![builder.elem(
                        alloc.alloc(),
                        NodeKind::Paragraph,
                        "p",
                        Vec::new(),
                        Vec::new(),
                    )],
                },
            ),
            Err(crate::StoreRejection::InvalidArgs(_))
        ));

        let _ = PartId::new("word/glossary/document.xml").unwrap();
    }
}
