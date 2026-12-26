use super::{
    APP_PROPS_NS, Arc, BTreeSet, DC_NS, MAX_TREE_DEPTH, NodeIdAllocator, NodeKind, OoxmlElement,
    OoxmlNode, OoxmlPackage, OoxmlPart, OoxmlText, PartAuditStats, PartId, PrivacyAuditReport,
    REL_TYPE_CORE_PROPERTIES, REL_TYPE_CUSTOM_PROPERTIES, REL_TYPE_EXTENDED_PROPERTIES,
    REL_TYPE_IMAGE, REL_TYPE_PEOPLE, REL_TYPE_PRINTER_SETTINGS, StoreError, StoreRejection,
    TargetMode, XmlNamespace, accept_all_revisions_in_part, collect_active_package_authors,
    collect_comment_part_ids, collect_custom_property_part_ids, collect_modeled_non_rels_ids,
    collect_people_part_ids, count_comments_across_package, count_custom_props_in_part,
    count_people_and_comment_pii, count_people_records_in_part, ensure_part, find_any_part_id,
    find_raw_part_id, image_has_metadata, is_comment_marker, is_comment_rel_type,
    is_counted_revision_local, is_extra_revision_marker_local, is_rpr, is_run_like, map_store_err,
    part_name_key, push_unique_part, read_app_properties_summary, read_core_properties,
    read_tracking_settings, rels_part_for, remove_part, remove_relationship, resolve_root_part_id,
    scrub_image_metadata_bytes, sync_content_types_bytes, sync_people_part,
};

pub(super) fn is_rsid_attr(attr: &crate::tree::OoxmlAttribute) -> bool {
    attr.namespace == XmlNamespace::Wml && attr.local_name.starts_with("rsid")
}

pub(super) fn scan_elem_audit_stats(elem: &OoxmlElement, depth: usize, stats: &mut PartAuditStats) {
    if depth > MAX_TREE_DEPTH {
        return;
    }
    stats.rsids += elem.attributes.iter().filter(|a| is_rsid_attr(a)).count();
    if elem.namespace == XmlNamespace::Wml {
        let local = elem.local_name.as_ref();
        if is_counted_revision_local(local) {
            stats.revisions += 1;
        }
        if matches!(local, "rsid" | "rsidRoot")
            || (local == "rsids"
                && !elem.children.iter().any(|c| {
                    c.as_element()
                        .is_some_and(|e| e.is_wml("rsid") || e.is_wml("rsidRoot"))
                }))
        {
            stats.rsids += 1;
        }
        if matches!(local, "printerSettings" | "saveThroughXslt") {
            stats.has_printer_or_xslt = true;
        }
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            scan_elem_audit_stats(ce, depth + 1, stats);
        }
    }
}

pub(super) fn collect_printer_settings_part_ids(pkg: &OoxmlPackage) -> Vec<PartId> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for rel in pkg.relationships().all() {
        if (rel.rel_type == REL_TYPE_PRINTER_SETTINGS || rel.rel_type.ends_with("/printerSettings"))
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && let Some(actual) = find_any_part_id(pkg, target)
            && seen.insert(part_name_key(actual.as_str()))
        {
            out.push(actual);
        }
    }
    for pid in pkg.parts().keys().chain(pkg.raw_parts().keys()) {
        let key = part_name_key(pid.as_str());
        if key.starts_with("word/printersettings/") && seen.insert(key) {
            out.push(pid.clone());
        }
    }
    out
}

pub(super) fn collect_image_part_ids(pkg: &OoxmlPackage) -> Vec<PartId> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for pid in pkg.raw_parts().keys() {
        let key = part_name_key(pid.as_str());
        if key.starts_with("word/media/") && seen.insert(key) {
            out.push(pid.clone());
        }
    }
    for rel in pkg.relationships().all() {
        if rel.rel_type == REL_TYPE_IMAGE
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && let Some(actual) = find_raw_part_id(pkg, target)
            && seen.insert(part_name_key(actual.as_str()))
        {
            out.push(actual);
        }
    }
    out
}

pub(super) fn is_accessibility_core_element(elem: &OoxmlElement) -> bool {
    matches!(elem.local_name.as_ref(), "title" | "language")
        && (elem.namespace.as_str() == DC_NS || elem.namespace == XmlNamespace::None)
}

/// Returns `true` when `docProps/core.xml` contains any non-empty property other than
/// accessibility-required Dublin Core `dc:title` and `dc:language`.
#[must_use]
pub fn core_part_has_privacy_metadata(pkg: &OoxmlPackage) -> bool {
    let core = read_core_properties(pkg);
    if core.subject.is_some()
        || core.creator.is_some()
        || core.keywords.is_some()
        || core.description.is_some()
        || core.category.is_some()
        || core.last_modified_by.is_some()
        || core.created.is_some()
        || core.modified.is_some()
    {
        return true;
    }
    resolve_root_part_id(pkg, REL_TYPE_CORE_PROPERTIES, "docProps/core.xml")
        .and_then(|pid| pkg.part(&pid))
        .is_some_and(|part| {
            part.root
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|e| !is_accessibility_core_element(e))
                .any(|e| {
                    e.children
                        .iter()
                        .any(|c| c.as_text().is_some_and(|t| !t.value.is_empty()))
                })
        })
}

pub(super) fn core_part_has_metadata(pkg: &OoxmlPackage) -> bool {
    let core = read_core_properties(pkg);
    if core.title.is_some()
        || core.subject.is_some()
        || core.creator.is_some()
        || core.keywords.is_some()
        || core.description.is_some()
        || core.category.is_some()
        || core.last_modified_by.is_some()
        || core.created.is_some()
        || core.modified.is_some()
    {
        return true;
    }
    resolve_root_part_id(pkg, REL_TYPE_CORE_PROPERTIES, "docProps/core.xml")
        .and_then(|pid| pkg.part(&pid))
        .is_some_and(|part| {
            part.root
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|e| {
                    e.children
                        .iter()
                        .any(|c| c.as_text().is_some_and(|t| !t.value.is_empty()))
                })
        })
}

/// Audits an OOXML package for identifying metadata, comments, revisions, RSIDs,
/// printer/XSLT settings, and embedded JPEG/PNG image metadata.
#[must_use]
pub fn audit_privacy_metadata(pkg: &OoxmlPackage) -> PrivacyAuditReport {
    let core = read_core_properties(pkg);
    let app = read_app_properties_summary(pkg);
    let custom_property_count = collect_custom_property_part_ids(pkg)
        .iter()
        .map(|pid| count_custom_props_in_part(pkg, pid))
        .sum();
    let comment_count = count_comments_across_package(pkg);

    let mut stats = PartAuditStats::default();
    for pid in collect_modeled_non_rels_ids(pkg) {
        if let Some(part) = pkg.part(&pid) {
            scan_elem_audit_stats(&part.root, 0, &mut stats);
        }
    }
    if read_tracking_settings(pkg).track_revisions {
        stats.revisions += 1;
    }

    let has_printer_rels = pkg.relationships().all().any(|r| {
        r.rel_type == REL_TYPE_PRINTER_SETTINGS || r.rel_type.ends_with("/printerSettings")
    });
    let has_printer_settings = stats.has_printer_or_xslt
        || has_printer_rels
        || !collect_printer_settings_part_ids(pkg).is_empty();

    let images_with_metadata = collect_image_part_ids(pkg)
        .iter()
        .filter(|pid| pkg.raw_part(pid).is_some_and(image_has_metadata))
        .count();
    let people_count = count_people_and_comment_pii(pkg);
    let zotero_pref_count = crate::zotero_prefs::count_zotero_pref_properties(pkg);

    PrivacyAuditReport {
        has_core_metadata: core_part_has_metadata(pkg),
        author: core.creator,
        last_saved_by: core.last_modified_by,
        company: app.company,
        custom_property_count,
        comment_count,
        revision_count: stats.revisions,
        rsid_count: stats.rsids,
        has_printer_settings,
        images_with_metadata,
        people_count,
        zotero_pref_count,
    }
}

pub(super) fn scrub_core_properties_part(
    pkg: &mut OoxmlPackage,
    preserve_accessibility: bool,
    touched: &mut Vec<PartId>,
) -> Result<usize, StoreRejection> {
    let Some(core_id) = resolve_root_part_id(pkg, REL_TYPE_CORE_PROPERTIES, "docProps/core.xml")
    else {
        return Ok(0);
    };
    let Some(part) = pkg.part(&core_id).cloned() else {
        return Ok(0);
    };
    let mut cleared = 0usize;
    let mut next_children = Vec::with_capacity(part.root.children.len());
    for node in &part.root.children {
        if let Some(elem) = node.as_element() {
            if preserve_accessibility && is_accessibility_core_element(elem) {
                next_children.push(node.clone());
                continue;
            }
            if elem
                .children
                .iter()
                .any(|c| c.as_text().is_some_and(|t| !t.value.is_empty()))
            {
                cleared += 1;
            }
            continue;
        }
        next_children.push(node.clone());
    }
    if next_children.len() == part.root.children.len() && cleared == 0 {
        return Ok(0);
    }
    let updated = OoxmlPart {
        part_id: part.part_id,
        content_type: part.content_type,
        root: part.root.with_children(next_children),
    };
    ensure_part(pkg, updated).map_err(map_store_err)?;
    push_unique_part(touched, core_id);
    Ok(cleared)
}

pub(super) fn is_app_elem_namespace(elem: &OoxmlElement) -> bool {
    elem.namespace.as_str() == APP_PROPS_NS || elem.namespace == XmlNamespace::None
}

pub(super) fn elem_text_value(elem: &OoxmlElement) -> String {
    let mut out = String::new();
    for child in &elem.children {
        if let Some(t) = child.as_text() {
            out.push_str(&t.value);
        }
    }
    out
}

pub(super) fn scrub_app_properties_part(
    pkg: &mut OoxmlPackage,
    touched: &mut Vec<PartId>,
) -> Result<usize, StoreRejection> {
    let Some(app_id) = resolve_root_part_id(pkg, REL_TYPE_EXTENDED_PROPERTIES, "docProps/app.xml")
    else {
        return Ok(0);
    };
    let Some(part) = pkg.part(&app_id).cloned() else {
        return Ok(0);
    };
    let mut alloc = NodeIdAllocator::from_part(&part);
    let mut cleared = 0usize;
    let mut changed = false;
    let mut next_children = Vec::with_capacity(part.root.children.len());

    for node in &part.root.children {
        let Some(elem) = node.as_element() else {
            next_children.push(node.clone());
            continue;
        };
        if !is_app_elem_namespace(elem) {
            next_children.push(node.clone());
            continue;
        }
        let local = elem.local_name.as_ref();
        if matches!(local, "Company" | "Manager" | "TotalTime" | "HyperlinkBase") {
            changed = true;
            if !elem_text_value(elem).is_empty() {
                cleared += 1;
            }
            continue;
        }
        if local == "Application" {
            let current = elem_text_value(elem);
            if !current.is_empty() && current != "Rocx" {
                changed = true;
                cleared += 1;
                let text_node = OoxmlNode::Text(Arc::new(OoxmlText {
                    id: alloc.alloc(),
                    value: Box::from("Rocx"),
                }));
                next_children.push(OoxmlNode::Element(elem.with_children(vec![text_node])));
                continue;
            }
        }
        next_children.push(node.clone());
    }

    if !changed {
        return Ok(0);
    }
    let updated = OoxmlPart {
        part_id: part.part_id,
        content_type: part.content_type,
        root: part.root.with_children(next_children),
    };
    ensure_part(pkg, updated).map_err(map_store_err)?;
    push_unique_part(touched, app_id);
    Ok(cleared)
}

pub(super) fn scrub_custom_properties(
    pkg: &mut OoxmlPackage,
    preserve_zotero_prefs: bool,
    touched: &mut Vec<PartId>,
) -> Result<usize, StoreRejection> {
    if preserve_zotero_prefs {
        let existing = crate::ops::lifecycle::read_custom_properties(pkg);
        let zotero_only: Vec<_> = existing
            .iter()
            .filter(|p| crate::zotero_prefs::is_zotero_pref_property_name(&p.name))
            .cloned()
            .collect();

        if !zotero_only.is_empty() {
            let removed = existing.len().saturating_sub(zotero_only.len());

            if removed > 0 {
                let summary =
                    crate::ops::lifecycle::apply_set_custom_properties(pkg, &zotero_only)?;

                for pid in summary.touched_parts {
                    push_unique_part(touched, pid);
                }
            }

            return Ok(removed);
        }
    }

    let mut removed = 0usize;
    for pid in collect_custom_property_part_ids(pkg) {
        let count = count_custom_props_in_part(pkg, &pid).max(1);
        if remove_part(pkg, &pid).map_err(map_store_err)? {
            removed += count;
            push_unique_part(touched, pid);
            if let Ok(root_rels) = rels_part_for(None) {
                push_unique_part(touched, root_rels);
            }
        }
    }
    let dangling: Vec<(Option<PartId>, String)> = pkg
        .relationships()
        .all()
        .filter(|r| r.rel_type == REL_TYPE_CUSTOM_PROPERTIES)
        .map(|r| (r.owner.clone(), r.id.clone()))
        .collect();
    for (owner, rid) in dangling {
        if remove_relationship(pkg, owner.as_ref(), &rid)
            .map_err(map_store_err)?
            .is_some()
            && let Ok(rels_id) = rels_part_for(owner.as_ref())
        {
            push_unique_part(touched, rels_id);
        }
    }
    Ok(removed)
}

pub(super) fn strip_all_comment_markers_in_elem(
    elem: &Arc<OoxmlElement>,
) -> (Option<Arc<OoxmlElement>>, bool) {
    if is_comment_marker(elem) {
        return (None, true);
    }
    let mut changed = false;
    let mut lost_comment_ref = false;
    let mut next_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if is_comment_marker(ce) {
            changed = true;
            if ce.kind == NodeKind::CommentReference || ce.is_wml("commentReference") {
                lost_comment_ref = true;
            }
            continue;
        }
        let (kept, sub_changed) = strip_all_comment_markers_in_elem(ce);
        if sub_changed {
            changed = true;
        }
        if let Some(k) = kept {
            next_children.push(OoxmlNode::Element(k));
        }
    }
    if !changed {
        return (Some(Arc::clone(elem)), false);
    }
    if lost_comment_ref
        && is_run_like(elem)
        && !next_children
            .iter()
            .any(|c| c.as_element().is_some_and(|e| !is_rpr(e)) || c.is_text())
    {
        return (None, true);
    }
    (Some(elem.with_children(next_children)), true)
}

pub(super) fn scrub_comments(
    pkg: &mut OoxmlPackage,
    touched: &mut Vec<PartId>,
) -> Result<usize, StoreRejection> {
    let expected_count = count_comments_across_package(pkg);
    for pid in collect_comment_part_ids(pkg) {
        if remove_part(pkg, &pid).map_err(map_store_err)? {
            push_unique_part(touched, pid);
        }
    }
    let dangling: Vec<(Option<PartId>, String)> = pkg
        .relationships()
        .all()
        .filter(|r| is_comment_rel_type(&r.rel_type))
        .map(|r| (r.owner.clone(), r.id.clone()))
        .collect();
    for (owner, rid) in dangling {
        if remove_relationship(pkg, owner.as_ref(), &rid)
            .map_err(map_store_err)?
            .is_some()
            && let Ok(rels_id) = rels_part_for(owner.as_ref())
        {
            push_unique_part(touched, rels_id);
        }
    }
    let main_id = pkg.main_part_id().clone();
    if let Ok(main_rels) = rels_part_for(Some(&main_id))
        && pkg.part(&main_rels).is_some()
    {
        push_unique_part(touched, main_rels);
    }

    for pid in collect_modeled_non_rels_ids(pkg) {
        let Some(part) = pkg.part(&pid).cloned() else {
            continue;
        };
        let (next_root_opt, changed) = strip_all_comment_markers_in_elem(&part.root);
        if !changed {
            continue;
        }
        let next_root = next_root_opt
            .ok_or_else(|| StoreRejection::InvalidOperation("missing part root".to_owned()))?;
        let updated = OoxmlPart {
            part_id: part.part_id,
            content_type: part.content_type,
            root: next_root,
        };
        ensure_part(pkg, updated).map_err(map_store_err)?;
        push_unique_part(touched, pid);
    }
    Ok(expected_count)
}

pub(super) fn strip_extra_revision_markers_in_elem(
    elem: &Arc<OoxmlElement>,
    is_settings: bool,
) -> (Arc<OoxmlElement>, bool) {
    let mut changed = false;
    let mut next_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if ce.namespace == XmlNamespace::Wml
            && (is_extra_revision_marker_local(&ce.local_name)
                || (is_settings && ce.local_name.as_ref() == "trackRevisions"))
        {
            changed = true;
            continue;
        }
        let (updated_ce, sub_changed) = strip_extra_revision_markers_in_elem(ce, false);
        if sub_changed {
            changed = true;
        }
        next_children.push(OoxmlNode::Element(updated_ce));
    }
    if changed {
        (elem.with_children(next_children), true)
    } else {
        (Arc::clone(elem), false)
    }
}

pub(super) fn scrub_revisions(
    pkg: &mut OoxmlPackage,
    touched: &mut Vec<PartId>,
) -> Result<usize, StoreRejection> {
    let mut resolved_count = usize::from(read_tracking_settings(pkg).track_revisions);
    let settings_key = crate::package_edit::settings_part_id(pkg)
        .map(|id| part_name_key(id.as_str()))
        .unwrap_or_else(|| "word/settings.xml".to_owned());

    for pid in collect_modeled_non_rels_ids(pkg) {
        let Some(orig_part) = pkg.part(&pid).cloned() else {
            continue;
        };
        let mut stats = PartAuditStats::default();
        scan_elem_audit_stats(&orig_part.root, 0, &mut stats);

        let mut part = orig_part;
        let mut changed = false;
        if let Some(accepted) = accept_all_revisions_in_part(&part)? {
            part = accepted;
            changed = true;
        }
        let is_settings = part_name_key(pid.as_str()) == settings_key;
        let (cleaned_root, extra_changed) =
            strip_extra_revision_markers_in_elem(&part.root, is_settings);
        if extra_changed {
            part = OoxmlPart {
                part_id: part.part_id,
                content_type: part.content_type,
                root: cleaned_root,
            };
            changed = true;
        }
        if changed {
            resolved_count += stats.revisions;
            ensure_part(pkg, part).map_err(map_store_err)?;
            push_unique_part(touched, pid);
        }
    }
    Ok(resolved_count)
}

pub(super) fn strip_rsids_in_elem(
    elem: &Arc<OoxmlElement>,
    stripped: &mut usize,
) -> (Arc<OoxmlElement>, bool) {
    let has_rsid_attr = elem.attributes.iter().any(is_rsid_attr);
    let next_attrs: Vec<_> = if has_rsid_attr {
        let mut kept = Vec::with_capacity(elem.attributes.len());
        for attr in &elem.attributes {
            if is_rsid_attr(attr) {
                *stripped += 1;
            } else {
                kept.push(attr.clone());
            }
        }
        kept
    } else {
        Vec::new()
    };

    let mut children_changed = false;
    let mut next_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if ce.namespace == XmlNamespace::Wml
            && matches!(ce.local_name.as_ref(), "rsids" | "rsid" | "rsidRoot")
        {
            children_changed = true;
            let mut sub = PartAuditStats::default();
            scan_elem_audit_stats(ce, 0, &mut sub);
            *stripped += sub.rsids.max(1);
            continue;
        }
        let (updated_ce, sub_changed) = strip_rsids_in_elem(ce, stripped);
        if sub_changed {
            children_changed = true;
        }
        next_children.push(OoxmlNode::Element(updated_ce));
    }

    if !has_rsid_attr && !children_changed {
        return (Arc::clone(elem), false);
    }
    let mut out = if children_changed {
        elem.with_children(next_children)
    } else {
        Arc::clone(elem)
    };
    if has_rsid_attr {
        out = out.with_attributes(next_attrs);
    }
    (out, true)
}

pub(super) fn scrub_rsids(
    pkg: &mut OoxmlPackage,
    touched: &mut Vec<PartId>,
) -> Result<usize, StoreRejection> {
    let mut stripped = 0usize;
    for pid in collect_modeled_non_rels_ids(pkg) {
        let Some(part) = pkg.part(&pid).cloned() else {
            continue;
        };
        let (next_root, changed) = strip_rsids_in_elem(&part.root, &mut stripped);
        if !changed {
            continue;
        }
        let updated = OoxmlPart {
            part_id: part.part_id,
            content_type: part.content_type,
            root: next_root,
        };
        ensure_part(pkg, updated).map_err(map_store_err)?;
        push_unique_part(touched, pid);
    }
    Ok(stripped)
}

pub(super) fn strip_printer_and_xslt_in_elem(
    elem: &Arc<OoxmlElement>,
    removed_count: &mut usize,
    xslt_rel_ids: &mut BTreeSet<String>,
) -> (Arc<OoxmlElement>, bool) {
    let mut changed = false;
    let mut next_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if ce.namespace == XmlNamespace::Wml
            && matches!(
                ce.local_name.as_ref(),
                "printerSettings" | "saveThroughXslt"
            )
        {
            changed = true;
            *removed_count += 1;
            if ce.local_name.as_ref() == "saveThroughXslt"
                && let Some(rid) = ce.attr(&XmlNamespace::Rels, "id")
            {
                xslt_rel_ids.insert(rid.to_owned());
            }
            continue;
        }
        let (updated_ce, sub_changed) =
            strip_printer_and_xslt_in_elem(ce, removed_count, xslt_rel_ids);
        if sub_changed {
            changed = true;
        }
        next_children.push(OoxmlNode::Element(updated_ce));
    }
    if changed {
        (elem.with_children(next_children), true)
    } else {
        (Arc::clone(elem), false)
    }
}

pub(super) fn part_matches_default_extension(part_name: &str, ext: &str) -> bool {
    let file_name = part_name.rsplit('/').next().unwrap_or(part_name);
    file_name
        .rsplit_once('.')
        .is_some_and(|(_, e)| e.eq_ignore_ascii_case(ext))
}

pub(super) fn cleanup_unused_printer_content_type_defaults(
    pkg: &mut OoxmlPackage,
) -> Result<(), StoreError> {
    let printer_defaults: Vec<(String, String)> = pkg
        .content_types()
        .resolved_defaults()
        .iter()
        .filter(|(_, ct)| ct.to_ascii_lowercase().contains("printersettings"))
        .map(|(ext, ct)| (ext.clone(), ct.clone()))
        .collect();
    if printer_defaults.is_empty() {
        return Ok(());
    }

    let mut next_ct = (*pkg.content_types).clone();
    let mut changed = false;
    for (ext, ct) in printer_defaults {
        let in_use = pkg.parts().keys().chain(pkg.raw_parts().keys()).any(|pid| {
            part_matches_default_extension(pid.as_str(), &ext)
                && !pkg
                    .content_types()
                    .resolved_overrides()
                    .contains_key(&part_name_key(pid.as_str()))
                && pkg.content_types().resolve(pid.as_str()) == Some(ct.as_str())
        });
        if !in_use {
            changed |= next_ct.remove_default(&ext);
        }
    }
    if changed {
        let next_xml = sync_content_types_bytes(&pkg.content_types_xml, &next_ct)?;
        pkg.content_types = Arc::new(next_ct);
        pkg.content_types_xml = Arc::new(next_xml);
    }
    Ok(())
}

pub(super) fn scrub_printer_and_author_settings(
    pkg: &mut OoxmlPackage,
    touched: &mut Vec<PartId>,
) -> Result<usize, StoreRejection> {
    let mut removed = 0usize;
    for pid in collect_printer_settings_part_ids(pkg) {
        if remove_part(pkg, &pid).map_err(map_store_err)? {
            removed += 1;
            push_unique_part(touched, pid);
        }
    }
    let dangling: Vec<(Option<PartId>, String)> = pkg
        .relationships()
        .all()
        .filter(|r| {
            r.rel_type == REL_TYPE_PRINTER_SETTINGS || r.rel_type.ends_with("/printerSettings")
        })
        .map(|r| (r.owner.clone(), r.id.clone()))
        .collect();
    for (owner, rid) in dangling {
        if remove_relationship(pkg, owner.as_ref(), &rid)
            .map_err(map_store_err)?
            .is_some()
        {
            removed += 1;
            if let Ok(rels_id) = rels_part_for(owner.as_ref()) {
                push_unique_part(touched, rels_id);
            }
        }
    }
    cleanup_unused_printer_content_type_defaults(pkg).map_err(map_store_err)?;

    let mut xslt_rels_by_part: Vec<(PartId, BTreeSet<String>)> = Vec::new();
    for pid in collect_modeled_non_rels_ids(pkg) {
        let Some(part) = pkg.part(&pid).cloned() else {
            continue;
        };
        let mut xslt_rids = BTreeSet::new();
        let (next_root, changed) =
            strip_printer_and_xslt_in_elem(&part.root, &mut removed, &mut xslt_rids);
        if !changed {
            continue;
        }
        let updated = OoxmlPart {
            part_id: part.part_id,
            content_type: part.content_type,
            root: next_root,
        };
        ensure_part(pkg, updated).map_err(map_store_err)?;
        push_unique_part(touched, pid.clone());
        if !xslt_rids.is_empty() {
            xslt_rels_by_part.push((pid, xslt_rids));
        }
    }
    for (owner, rids) in xslt_rels_by_part {
        for rid in rids {
            if remove_relationship(pkg, Some(&owner), &rid)
                .map_err(map_store_err)?
                .is_some()
                && let Ok(rels_id) = rels_part_for(Some(&owner))
            {
                push_unique_part(touched, rels_id);
            }
        }
    }
    Ok(removed)
}

pub(super) fn scrub_media_images(pkg: &mut OoxmlPackage, touched: &mut Vec<PartId>) -> usize {
    let mut scrubbed = 0usize;
    for pid in collect_image_part_ids(pkg) {
        let Some(cleaned) = pkg.raw_part(&pid).and_then(scrub_image_metadata_bytes) else {
            continue;
        };
        Arc::make_mut(&mut pkg.raw_parts).insert(pid.clone(), cleaned);
        push_unique_part(touched, pid);
        scrubbed += 1;
    }
    scrubbed
}

pub(super) fn scrub_people_parts(
    pkg: &mut OoxmlPackage,
    touched: &mut Vec<PartId>,
) -> Result<usize, StoreRejection> {
    let mut removed = 0usize;
    for pid in collect_people_part_ids(pkg) {
        let count = count_people_records_in_part(pkg, &pid).max(1);
        if remove_part(pkg, &pid).map_err(map_store_err)? {
            removed += count;
            push_unique_part(touched, pid);
        }
    }
    let dangling: Vec<(Option<PartId>, String)> = pkg
        .relationships()
        .all()
        .filter(|r| r.rel_type == REL_TYPE_PEOPLE)
        .map(|r| (r.owner.clone(), r.id.clone()))
        .collect();
    for (owner, rid) in dangling {
        if remove_relationship(pkg, owner.as_ref(), &rid)
            .map_err(map_store_err)?
            .is_some()
            && let Ok(rels_id) = rels_part_for(owner.as_ref())
        {
            push_unique_part(touched, rels_id);
        }
    }
    let main_id = pkg.main_part_id().clone();
    if let Ok(main_rels) = rels_part_for(Some(&main_id))
        && pkg.part(&main_rels).is_some()
        && removed > 0
    {
        push_unique_part(touched, main_rels);
    }
    Ok(removed)
}

pub(super) fn prune_people_to_active_authors(
    pkg: &mut OoxmlPackage,
    touched: &mut Vec<PartId>,
) -> Result<usize, StoreRejection> {
    let before: usize = collect_people_part_ids(pkg)
        .iter()
        .map(|pid| count_people_records_in_part(pkg, pid))
        .sum();
    if before == 0 {
        return Ok(0);
    }
    let active = collect_active_package_authors(pkg);
    sync_people_part(pkg, &active, true, touched)?;
    let after: usize = collect_people_part_ids(pkg)
        .iter()
        .map(|pid| count_people_records_in_part(pkg, pid))
        .sum();
    Ok(before.saturating_sub(after))
}
