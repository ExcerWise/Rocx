//! Lossless `[MS-OE376]` `word/customizations.xml` (`<wne:tcg>`) style keyboard shortcut store.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STD;
use rocx_contracts::{NodeId, PartId};
use serde::{Deserialize, Serialize};

use crate::errors::{StoreError, StoreRejection};
use crate::namespaces::{PrefixTag, RELS_NS, XmlNamespace};
use crate::opc::{CONTENT_TYPE_KEYMAP_CUSTOMIZATIONS, REL_TYPE_KEYMAP_CUSTOMIZATIONS, TargetMode};
use crate::opc_names::{part_name_key, rels_part_for};
use crate::package::OoxmlPackage;
use crate::package_edit::{add_relationship, ensure_part, remove_part, remove_relationship};
use crate::tree::{
    ElementMeta, NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPart,
};
use crate::xml::NamespaceBinding;

const DEFAULT_CUSTOMIZATIONS_PATH: &str = "word/customizations.xml";
const DEFAULT_CUSTOMIZATIONS_TARGET: &str = "customizations.xml";

/// One document- or template-specific keyboard shortcut bound to a style in `word/customizations.xml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StyleShortcutBinding {
    /// Target style identifier (`w:styleId`).
    pub style_id: String,
    /// Word `wne:kcmPrimary` keymap code (high byte: `0x01=Shift`, `0x02=Ctrl`, `0x04=Alt`; low byte: VK).
    pub kcm_primary: u16,
}

fn wne_attr<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    elem.attributes
        .iter()
        .find(|a| {
            (a.namespace == XmlNamespace::Wne || a.namespace == XmlNamespace::None)
                && a.local_name.as_ref() == local
        })
        .map(|a| a.value.as_ref())
}

fn is_wne(elem: &OoxmlElement, local: &str) -> bool {
    elem.namespace == XmlNamespace::Wne && elem.local_name.as_ref() == local
}

fn make_wne_attr(local: &str, value: impl Into<Box<str>>) -> OoxmlAttribute {
    OoxmlAttribute::new(XmlNamespace::Wne, local, Some(Arc::from("wne")), value)
}

fn make_wne_elem(
    id: NodeId,
    local: &str,
    attributes: Vec<OoxmlAttribute>,
    children: Vec<OoxmlNode>,
    bindings: Arc<[NamespaceBinding]>,
) -> Arc<OoxmlElement> {
    Arc::new(OoxmlElement {
        id,
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::Wne,
        namespace: XmlNamespace::Wne,
        local_name: Arc::from(local),
        meta: ElementMeta::from_parts(None, bindings),
        attributes: attributes.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

fn encode_style_arg_value(style_id: &str) -> String {
    let mut bytes = Vec::with_capacity(style_id.len() * 2);
    for unit in style_id.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    BASE64_STD.encode(&bytes)
}

fn decode_style_arg_value(encoded: &str) -> Option<String> {
    let raw = BASE64_STD.decode(encoded.trim()).ok()?;
    if raw.is_empty() {
        return None;
    }
    if raw.len().is_multiple_of(2) {
        let mut units = Vec::with_capacity(raw.len() / 2);
        for &[b0, b1] in raw.as_chunks::<2>().0 {
            let u = u16::from_le_bytes([b0, b1]);
            units.push(u);
        }
        while units.last() == Some(&0) {
            units.pop();
        }
        if let Ok(s) = String::from_utf16(&units) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    String::from_utf8(raw)
        .ok()
        .map(|s| s.trim_matches('\0').trim().to_owned())
        .filter(|s| !s.is_empty())
}

fn builtin_fci_to_style_id(fci_name: &str) -> Option<&'static str> {
    match fci_name {
        "ApplyHeading1" => Some("Heading1"),
        "ApplyHeading2" => Some("Heading2"),
        "ApplyHeading3" => Some("Heading3"),
        "ApplyHeading4" => Some("Heading4"),
        "ApplyHeading5" => Some("Heading5"),
        "ApplyHeading6" => Some("Heading6"),
        "ApplyHeading7" => Some("Heading7"),
        "ApplyHeading8" => Some("Heading8"),
        "ApplyHeading9" => Some("Heading9"),
        "Normal" | "ApplyNormal" => Some("Normal"),
        _ => None,
    }
}

fn parse_kcm_hex(raw: &str) -> Option<u16> {
    u16::from_str_radix(raw.trim(), 16).ok()
}

fn find_customizations_part_id(pkg: &OoxmlPackage) -> Option<PartId> {
    if let Some(rel) = pkg
        .relationships()
        .find_by_type(Some(pkg.main_part_id()), REL_TYPE_KEYMAP_CUSTOMIZATIONS)
        && rel.target_mode == TargetMode::Internal
        && let Some(target) = &rel.resolved_target
        && pkg.part(target).is_some()
    {
        return Some(target.clone());
    }
    let fallback = PartId::new(DEFAULT_CUSTOMIZATIONS_PATH).ok()?;
    pkg.part(&fallback).map(|_| fallback)
}

fn collect_style_acds(root: &OoxmlElement) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for child in &root.children {
        let Some(acds) = child.as_element().filter(|e| is_wne(e, "acds")) else {
            continue;
        };
        for entry in &acds.children {
            let Some(acd) = entry.as_element().filter(|e| is_wne(e, "acd")) else {
                continue;
            };
            let Some(acd_name) = wne_attr(acd, "acdName") else {
                continue;
            };
            let based_on = wne_attr(acd, "fciBasedOn").unwrap_or("");
            if !based_on.eq_ignore_ascii_case("Style")
                && !based_on.eq_ignore_ascii_case("ApplyStyleName")
            {
                continue;
            }
            if let Some(arg) = wne_attr(acd, "argValue")
                && let Some(style_id) = decode_style_arg_value(arg)
            {
                map.insert(acd_name.to_owned(), style_id);
            }
        }
    }
    map
}

fn keymap_target_style(
    keymap: &OoxmlElement,
    style_acds: &BTreeMap<String, String>,
) -> Option<String> {
    for child in &keymap.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if is_wne(ce, "acd")
            && let Some(acd_name) = wne_attr(ce, "acdName")
            && let Some(style_id) = style_acds.get(acd_name)
        {
            return Some(style_id.clone());
        }
        if is_wne(ce, "fci")
            && let Some(fci_name) = wne_attr(ce, "fciName")
            && let Some(style_id) = builtin_fci_to_style_id(fci_name)
        {
            return Some(style_id.to_owned());
        }
    }
    None
}

/// Reads all style-bound keyboard shortcuts stored in `word/customizations.xml`.
#[must_use]
pub fn read_style_shortcuts(pkg: &OoxmlPackage) -> Vec<StyleShortcutBinding> {
    let Some(part_id) = find_customizations_part_id(pkg) else {
        return Vec::new();
    };
    let Some(part) = pkg.part(&part_id) else {
        return Vec::new();
    };
    if !is_wne(&part.root, "tcg") {
        return Vec::new();
    }
    let style_acds = collect_style_acds(&part.root);
    let mut out = Vec::new();
    let mut seen_styles = HashSet::new();
    for child in &part.root.children {
        let Some(keymaps) = child.as_element().filter(|e| is_wne(e, "keymaps")) else {
            continue;
        };
        for km_node in &keymaps.children {
            let Some(km) = km_node.as_element().filter(|e| is_wne(e, "keymap")) else {
                continue;
            };
            if wne_attr(km, "kcmSecondary").is_some() {
                continue;
            }
            let Some(kcm_raw) = wne_attr(km, "kcmPrimary") else {
                continue;
            };
            let Some(kcm_primary) = parse_kcm_hex(kcm_raw) else {
                continue;
            };
            if let Some(style_id) = keymap_target_style(km, &style_acds)
                && seen_styles.insert(style_id.clone())
            {
                out.push(StyleShortcutBinding {
                    style_id,
                    kcm_primary,
                });
            }
        }
    }
    out
}

fn tcg_child_rank(elem: &OoxmlElement) -> usize {
    if is_wne(elem, "keymaps") {
        0
    } else if is_wne(elem, "keymapsBad") {
        1
    } else if is_wne(elem, "toolbars") {
        2
    } else if is_wne(elem, "acds") {
        3
    } else {
        4
    }
}

fn sort_tcg_children(mut children: Vec<OoxmlNode>) -> Vec<OoxmlNode> {
    children.sort_by_key(|n| n.as_element().map_or(5, |e| tcg_child_rank(e)));
    children
}

fn next_unique_acd_name(used: &HashSet<String>) -> String {
    let mut idx = 0usize;
    loop {
        let cand = format!("rocxStyle_{idx}");
        if !used.contains(&cand) {
            return cand;
        }
        idx += 1;
    }
}

fn collect_all_acd_names(acds_children: &[OoxmlNode]) -> HashSet<String> {
    acds_children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| is_wne(e, "acd"))
        .filter_map(|e| wne_attr(e, "acdName").map(str::to_owned))
        .collect()
}

fn map_store_err(err: StoreError) -> StoreRejection {
    match err {
        StoreError::TreeInvariant { code, .. } => StoreRejection::TreeInvariant(code),
        StoreError::PackageInvariant { code, .. } => StoreRejection::PackageInvariant(code),
        other => StoreRejection::InvalidOperation(other.to_string()),
    }
}

fn push_unique(list: &mut Vec<PartId>, id: PartId) {
    if !list.contains(&id) {
        list.push(id);
    }
}

fn create_empty_tcg_part(part_id: PartId) -> OoxmlPart {
    let bindings = Arc::from(vec![
        NamespaceBinding {
            prefix: "r".to_owned(),
            namespace: XmlNamespace::Rels,
        },
        NamespaceBinding {
            prefix: "wne".to_owned(),
            namespace: XmlNamespace::Wne,
        },
    ]);
    let root = make_wne_elem(NodeId(1), "tcg", Vec::new(), Vec::new(), bindings);
    OoxmlPart {
        part_id,
        content_type: CONTENT_TYPE_KEYMAP_CUSTOMIZATIONS.to_owned(),
        root,
    }
}

fn filter_keymaps_and_acds(
    root: &OoxmlElement,
    style_id: &str,
    kcm_primary: Option<u16>,
) -> (Vec<OoxmlNode>, Vec<OoxmlNode>, Vec<OoxmlNode>) {
    let style_acds = collect_style_acds(root);
    let mut removed_acds: HashSet<String> = style_acds
        .iter()
        .filter(|(_, sid)| sid.as_str() == style_id)
        .map(|(acd, _)| acd.clone())
        .collect();

    let mut other_tcg_children = Vec::new();
    let mut keymap_nodes = Vec::new();
    let mut acd_nodes = Vec::new();

    for child in &root.children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        if is_wne(elem, "keymaps") {
            for km_node in &elem.children {
                let Some(km) = km_node.as_element() else {
                    continue;
                };
                if is_wne(km, "keymap") && wne_attr(km, "kcmSecondary").is_none() {
                    let target_style = keymap_target_style(km, &style_acds);
                    let km_kcm = wne_attr(km, "kcmPrimary").and_then(parse_kcm_hex);
                    let conflicts_chord =
                        kcm_primary.is_some() && km_kcm == kcm_primary && target_style.is_some();
                    let matches_style = target_style.as_deref() == Some(style_id);
                    if matches_style || conflicts_chord {
                        for acd_ref in km.children.iter().filter_map(OoxmlNode::as_element) {
                            if is_wne(acd_ref, "acd")
                                && let Some(name) = wne_attr(acd_ref, "acdName")
                            {
                                removed_acds.insert(name.to_owned());
                            }
                        }
                        continue;
                    }
                }
                keymap_nodes.push(km_node.clone());
            }
        } else if is_wne(elem, "acds") {
            acd_nodes.extend(elem.children.iter().cloned());
        } else {
            other_tcg_children.push(child.clone());
        }
    }

    acd_nodes.retain(|n| {
        n.as_element()
            .filter(|e| is_wne(e, "acd"))
            .and_then(|e| wne_attr(e, "acdName"))
            .is_none_or(|name| !removed_acds.contains(name))
    });

    (other_tcg_children, keymap_nodes, acd_nodes)
}

/// Inserts, replaces, or removes a document-specific style keyboard shortcut in `word/customizations.xml`.
pub fn upsert_style_shortcut(
    pkg: &mut OoxmlPackage,
    style_id: &str,
    kcm_primary: Option<u16>,
) -> Result<Vec<PartId>, StoreRejection> {
    if style_id.trim().is_empty() {
        return Err(StoreRejection::InvalidArgs(
            "style_id cannot be empty".to_owned(),
        ));
    }
    let existing_part_id = find_customizations_part_id(pkg);
    if kcm_primary.is_none() && existing_part_id.is_none() {
        return Ok(Vec::new());
    }

    let part_id = existing_part_id
        .clone()
        .unwrap_or_else(|| PartId::new(DEFAULT_CUSTOMIZATIONS_PATH).expect("valid part path"));
    let part = existing_part_id
        .as_ref()
        .and_then(|id| pkg.part(id).cloned())
        .unwrap_or_else(|| create_empty_tcg_part(part_id.clone()));

    let mut alloc = NodeIdAllocator::from_part(&part);
    let (mut next_tcg_children, mut keymap_nodes, mut acd_nodes) =
        filter_keymaps_and_acds(&part.root, style_id, kcm_primary);

    if let Some(kcm) = kcm_primary {
        let used_names = collect_all_acd_names(&acd_nodes);
        let acd_name = next_unique_acd_name(&used_names);
        let arg_val = encode_style_arg_value(style_id);

        let acd_elem = make_wne_elem(
            alloc.next_id(),
            "acd",
            vec![
                make_wne_attr("argValue", arg_val),
                make_wne_attr("fciBasedOn", "Style"),
                make_wne_attr("acdName", acd_name.clone()),
            ],
            Vec::new(),
            Arc::from([]),
        );
        acd_nodes.push(OoxmlNode::Element(acd_elem));

        let km_acd = make_wne_elem(
            alloc.next_id(),
            "acd",
            vec![make_wne_attr("acdName", acd_name)],
            Vec::new(),
            Arc::from([]),
        );
        let km_elem = make_wne_elem(
            alloc.next_id(),
            "keymap",
            vec![make_wne_attr("kcmPrimary", format!("{kcm:04X}"))],
            vec![OoxmlNode::Element(km_acd)],
            Arc::from([]),
        );
        keymap_nodes.push(OoxmlNode::Element(km_elem));
    }

    if !keymap_nodes.is_empty() {
        let existing_km = part
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| is_wne(e, "keymaps"));
        let km_container = match existing_km {
            Some(el) => el.with_children(keymap_nodes),
            None => make_wne_elem(
                alloc.next_id(),
                "keymaps",
                Vec::new(),
                keymap_nodes,
                Arc::from([]),
            ),
        };
        next_tcg_children.push(OoxmlNode::Element(km_container));
    }

    if !acd_nodes.is_empty() {
        let existing_acds = part
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| is_wne(e, "acds"));
        let acds_container = match existing_acds {
            Some(el) => el.with_children(acd_nodes),
            None => make_wne_elem(
                alloc.next_id(),
                "acds",
                Vec::new(),
                acd_nodes,
                Arc::from([]),
            ),
        };
        next_tcg_children.push(OoxmlNode::Element(acds_container));
    }

    let mut touched = Vec::new();
    let main_id = pkg.main_part_id().clone();
    let rels_id = rels_part_for(Some(&main_id)).map_err(map_store_err)?;

    if next_tcg_children.is_empty() {
        let existing_rels: Vec<String> = pkg
            .relationships()
            .for_owner(Some(&main_id))
            .iter()
            .filter(|r| r.rel_type == REL_TYPE_KEYMAP_CUSTOMIZATIONS)
            .map(|r| r.id.clone())
            .collect();
        for rid in existing_rels {
            if remove_relationship(pkg, Some(&main_id), &rid)
                .map_err(map_store_err)?
                .is_some()
            {
                push_unique(&mut touched, rels_id.clone());
            }
        }
        if remove_part(pkg, &part_id).map_err(map_store_err)? {
            push_unique(&mut touched, part_id);
        }
        return Ok(touched);
    }

    let updated_part = OoxmlPart {
        part_id: part_id.clone(),
        content_type: CONTENT_TYPE_KEYMAP_CUSTOMIZATIONS.to_owned(),
        root: part
            .root
            .with_children(sort_tcg_children(next_tcg_children)),
    };
    let unchanged = pkg
        .part(&part_id)
        .is_some_and(|cur| cur.root == updated_part.root);
    if !unchanged {
        ensure_part(pkg, updated_part).map_err(map_store_err)?;
        push_unique(&mut touched, part_id.clone());
    }

    let has_rel = pkg
        .relationships()
        .for_owner(Some(&main_id))
        .iter()
        .any(|r| {
            r.rel_type == REL_TYPE_KEYMAP_CUSTOMIZATIONS
                && r.resolved_target
                    .as_ref()
                    .is_some_and(|t| part_name_key(t.as_str()) == part_name_key(part_id.as_str()))
        });
    if !has_rel {
        let _ = add_relationship(
            pkg,
            Some(&main_id),
            REL_TYPE_KEYMAP_CUSTOMIZATIONS,
            DEFAULT_CUSTOMIZATIONS_TARGET,
            TargetMode::Internal,
        )
        .map_err(map_store_err)?;
        push_unique(&mut touched, rels_id);
    }

    // Ensure `xmlns:r` isn't stripped if RELS_NS is referenced in existing parts.
    let _ = RELS_NS;
    Ok(touched)
}

/// Removes any style keyboard shortcut targeting `style_id` from `word/customizations.xml`.
pub fn remove_style_shortcut(
    pkg: &mut OoxmlPackage,
    style_id: &str,
) -> Result<Vec<PartId>, StoreRejection> {
    upsert_style_shortcut(pkg, style_id, None)
}

/// Re-keys a style keyboard shortcut from `old_style_id` to `new_style_id` when a style ID is renamed.
pub fn rename_style_shortcut(
    pkg: &mut OoxmlPackage,
    old_style_id: &str,
    new_style_id: &str,
) -> Result<Vec<PartId>, StoreRejection> {
    if old_style_id == new_style_id {
        return Ok(Vec::new());
    }
    let existing = read_style_shortcuts(pkg)
        .into_iter()
        .find(|b| b.style_id == old_style_id);
    let Some(binding) = existing else {
        return Ok(Vec::new());
    };
    let mut touched = upsert_style_shortcut(pkg, old_style_id, None)?;
    for pid in upsert_style_shortcut(pkg, new_style_id, Some(binding.kcm_primary))? {
        push_unique(&mut touched, pid);
    }
    Ok(touched)
}

/// Imports style keyboard shortcuts from `src` (`.dotx` template or document) into `dst`.
pub fn import_style_shortcuts_from_template(
    dst: &mut OoxmlPackage,
    src: &OoxmlPackage,
    overwrite_existing: bool,
) -> Result<Vec<PartId>, StoreError> {
    let src_bindings = read_style_shortcuts(src);
    if src_bindings.is_empty() {
        return Ok(Vec::new());
    }
    let existing = read_style_shortcuts(dst);
    let mut touched = Vec::new();
    for binding in src_bindings {
        let already_bound = existing
            .iter()
            .any(|e| e.style_id == binding.style_id || e.kcm_primary == binding.kcm_primary);
        if already_bound && !overwrite_existing {
            continue;
        }
        let changed = upsert_style_shortcut(dst, &binding.style_id, Some(binding.kcm_primary))
            .map_err(|r| StoreError::InvalidArgs(r.to_string()))?;
        for pid in changed {
            push_unique(&mut touched, pid);
        }
    }
    Ok(touched)
}

#[cfg(test)]
mod tests;
