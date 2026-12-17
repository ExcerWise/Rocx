use super::{
    DSP_NS, NodeId, OoxmlElement, OoxmlPackage, OoxmlPart, PartId, REL_TYPE_DIAGRAM_DRAWING,
    TargetMode, XmlNamespace, find_element_in_part, is_dgm_elem,
};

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

pub(in super::super) fn resolve_rel_part<'a>(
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

pub(in super::super) fn find_data_model_ext_el(root: &OoxmlElement) -> Option<&OoxmlElement> {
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

pub(in super::super) fn part_numeric_suffix(part_id: &PartId) -> Option<u32> {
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
