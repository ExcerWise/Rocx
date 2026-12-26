use super::{
    Arc, BTreeSet, LifecycleSummary, MAX_TREE_DEPTH, NodeKind, OoxmlElement, OoxmlNode,
    OoxmlPackage, OoxmlPart, PartId, PrivacyScrubOptions, PrivacyScrubReport, StoreRejection,
    StoryScope, W16CEX_NS, W16SE_NS, XmlNamespace, collect_comment_mailto_rids,
    collect_comment_part_ids, ensure_part, is_main_comments_part, is_modern_comment_pii_elem_local,
    map_store_err, prune_people_to_active_authors, push_unique_part, rels_part_for,
    remove_empty_rels_part, remove_relationship, scrub_app_properties_part, scrub_comments,
    scrub_core_properties_part, scrub_custom_properties, scrub_media_images, scrub_people_parts,
    scrub_printer_and_author_settings, scrub_revisions, scrub_rsids,
};

pub(super) fn scrub_comment_element_attributes(
    elem: Arc<OoxmlElement>,
    scrubbed: &mut usize,
    changed: &mut bool,
) -> Arc<OoxmlElement> {
    if elem.kind != NodeKind::Comment && !elem.is_wml("comment") {
        return elem;
    }
    let mut next_attrs = Vec::with_capacity(elem.attributes.len());
    let mut attr_changed = false;
    for attr in &elem.attributes {
        if attr.namespace == XmlNamespace::Wml && attr.local_name.as_ref() == "author" {
            if attr.value.as_ref() != "Author" {
                *scrubbed += 1;
                attr_changed = true;
                let mut updated_attr = attr.clone();
                updated_attr.value = Box::from("Author");
                next_attrs.push(updated_attr);
            } else {
                next_attrs.push(attr.clone());
            }
        } else if (attr.namespace == XmlNamespace::Wml
            && matches!(attr.local_name.as_ref(), "initials" | "date"))
            || matches!(
                attr.local_name.as_ref(),
                "userId" | "providerId" | "assignee" | "assigneeUserId"
            )
        {
            *scrubbed += 1;
            attr_changed = true;
        } else {
            next_attrs.push(attr.clone());
        }
    }
    if attr_changed {
        *changed = true;
        return elem.with_attributes(next_attrs);
    }
    elem
}

pub(super) fn unwrap_scrubbed_comment_children(
    elem: &OoxmlElement,
    depth: usize,
    mailto_rids: &BTreeSet<String>,
    scrubbed: &mut usize,
    keep_non_elements: bool,
) -> Vec<OoxmlNode> {
    let mut unwrapped = Vec::new();
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            let (sub_nodes, _) = scrub_comment_inline_pii(ce, depth + 1, mailto_rids, scrubbed);
            unwrapped.extend(sub_nodes);
        } else if keep_non_elements {
            unwrapped.push(child.clone());
        }
    }
    unwrapped
}

pub(super) fn scrub_comment_inline_pii(
    elem: &Arc<OoxmlElement>,
    depth: usize,
    mailto_rids: &BTreeSet<String>,
    scrubbed: &mut usize,
) -> (Vec<OoxmlNode>, bool) {
    if depth > MAX_TREE_DEPTH {
        return (vec![OoxmlNode::Element(Arc::clone(elem))], false);
    }
    let local = elem.local_name.as_ref();
    if is_modern_comment_pii_elem_local(local)
        && matches!(elem.namespace.as_str(), W16SE_NS | W16CEX_NS)
    {
        *scrubbed += 1;
        return (
            unwrap_scrubbed_comment_children(elem, depth, mailto_rids, scrubbed, false),
            true,
        );
    }
    if (elem.kind == NodeKind::Hyperlink || elem.is_wml("hyperlink"))
        && elem
            .attr(&XmlNamespace::Rels, "id")
            .is_some_and(|rid| mailto_rids.contains(rid))
    {
        *scrubbed += 1;
        return (
            unwrap_scrubbed_comment_children(elem, depth, mailto_rids, scrubbed, true),
            true,
        );
    }

    let mut changed = false;
    let mut next_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        let (sub_nodes, sub_changed) =
            scrub_comment_inline_pii(ce, depth + 1, mailto_rids, scrubbed);
        changed |= sub_changed;
        next_children.extend(sub_nodes);
    }

    let out_elem = if changed {
        elem.with_children(next_children)
    } else {
        Arc::clone(elem)
    };
    let out_elem = scrub_comment_element_attributes(out_elem, scrubbed, &mut changed);
    (vec![OoxmlNode::Element(out_elem)], changed)
}

pub(super) fn scrub_extensible_pii_elem(
    elem: &Arc<OoxmlElement>,
    depth: usize,
    scrubbed: &mut usize,
) -> (Option<Arc<OoxmlElement>>, bool) {
    if depth > MAX_TREE_DEPTH {
        return (Some(Arc::clone(elem)), false);
    }
    let local = elem.local_name.as_ref();
    if local == "mention" && matches!(elem.namespace.as_str(), W16SE_NS | W16CEX_NS) {
        *scrubbed += 1;
        return (None, true);
    }
    let mut changed = false;
    let mut next_attrs = Vec::with_capacity(elem.attributes.len());
    for attr in &elem.attributes {
        let attr_local = attr.local_name.as_ref();
        let is_reaction_author = local == "reaction" && attr_local == "author";
        if is_reaction_author {
            if attr.value.as_ref() != "Author" {
                *scrubbed += 1;
                changed = true;
                let mut updated = attr.clone();
                updated.value = Box::from("Author");
                next_attrs.push(updated);
            } else {
                next_attrs.push(attr.clone());
            }
        } else if matches!(
            attr_local,
            "dateUtc" | "date" | "assignee" | "assigneeUserId" | "providerId" | "userId" | "author"
        ) {
            *scrubbed += 1;
            changed = true;
        } else {
            next_attrs.push(attr.clone());
        }
    }

    let mut next_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        let (kept, sub_changed) = scrub_extensible_pii_elem(ce, depth + 1, scrubbed);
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
    (
        Some(
            elem.with_attributes(next_attrs)
                .with_children(next_children),
        ),
        true,
    )
}

pub(super) fn scrub_modern_comment_pii(
    pkg: &mut OoxmlPackage,
    touched: &mut Vec<PartId>,
) -> Result<usize, StoreRejection> {
    let mut scrubbed = 0usize;
    for pid in collect_comment_part_ids(pkg) {
        let Some(part) = pkg.part(&pid).cloned() else {
            continue;
        };
        if is_main_comments_part(pkg, &part) {
            let mailto_rids = collect_comment_mailto_rids(pkg, &pid);
            let (nodes, changed) =
                scrub_comment_inline_pii(&part.root, 0, &mailto_rids, &mut scrubbed);
            if changed && let Some(OoxmlNode::Element(next_root)) = nodes.into_iter().next() {
                let updated = OoxmlPart {
                    part_id: part.part_id,
                    content_type: part.content_type,
                    root: next_root,
                };
                ensure_part(pkg, updated).map_err(map_store_err)?;
                push_unique_part(touched, pid.clone());
            }
            for rid in mailto_rids {
                if remove_relationship(pkg, Some(&pid), &rid)
                    .map_err(map_store_err)?
                    .is_some()
                    && let Ok(rels_id) = rels_part_for(Some(&pid))
                {
                    let _ = remove_empty_rels_part(pkg, Some(&pid)).map_err(map_store_err)?;
                    push_unique_part(touched, rels_id);
                }
            }
        } else if let (Some(OoxmlNode::Element(next_root)), true) = {
            let (opt, ch) = scrub_extensible_pii_elem(&part.root, 0, &mut scrubbed);
            (opt.map(OoxmlNode::Element), ch)
        } {
            let updated = OoxmlPart {
                part_id: part.part_id,
                content_type: part.content_type,
                root: next_root,
            };
            ensure_part(pkg, updated).map_err(map_store_err)?;
            push_unique_part(touched, pid);
        }
    }
    Ok(scrubbed)
}

pub(crate) fn apply_scrub_privacy_metadata_with_summary(
    pkg: &mut OoxmlPackage,
    opts: &PrivacyScrubOptions,
) -> Result<(PrivacyScrubReport, LifecycleSummary), StoreRejection> {
    let mut touched_parts = Vec::new();
    let mut report = PrivacyScrubReport::default();

    if opts.strip_core_properties {
        report.cleared_core_fields = scrub_core_properties_part(
            pkg,
            opts.preserve_accessibility_properties,
            &mut touched_parts,
        )?;
    }
    if opts.strip_app_properties {
        report.cleared_app_fields = scrub_app_properties_part(pkg, &mut touched_parts)?;
    }
    if opts.strip_custom_properties {
        report.removed_custom_properties =
            scrub_custom_properties(pkg, opts.preserve_zotero_prefs, &mut touched_parts)?;
    }
    if opts.strip_comments {
        report.removed_comments = scrub_comments(pkg, &mut touched_parts)?;
    }
    if opts.accept_and_strip_revisions {
        report.resolved_revisions = scrub_revisions(pkg, &mut touched_parts)?;
    }
    if opts.strip_rsids {
        report.stripped_rsids = scrub_rsids(pkg, &mut touched_parts)?;
    }
    if opts.strip_printer_and_author_settings {
        report.removed_printer_settings =
            scrub_printer_and_author_settings(pkg, &mut touched_parts)?;
        report.removed_people += scrub_people_parts(pkg, &mut touched_parts)?;
        if !opts.strip_comments {
            report.removed_people += scrub_modern_comment_pii(pkg, &mut touched_parts)?;
        }
    } else if opts.strip_core_properties || (opts.strip_comments && opts.accept_and_strip_revisions)
    {
        report.removed_people += scrub_people_parts(pkg, &mut touched_parts)?;
    } else if opts.strip_comments || opts.accept_and_strip_revisions {
        report.removed_people += prune_people_to_active_authors(pkg, &mut touched_parts)?;
    }
    if opts.strip_image_metadata {
        report.scrubbed_images = scrub_media_images(pkg, &mut touched_parts);
    }

    pkg.validate_invariants().map_err(map_store_err)?;

    Ok((
        report,
        LifecycleSummary {
            story: StoryScope::Body,
            dirty_nodes: Vec::new(),
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts,
        },
    ))
}

/// Strips selected identifying metadata, comments, tracked revisions, RSIDs,
/// printer/author settings, and embedded JPEG/PNG metadata from `pkg`.
pub fn apply_scrub_privacy_metadata(
    pkg: &mut OoxmlPackage,
    opts: &PrivacyScrubOptions,
) -> Result<PrivacyScrubReport, StoreRejection> {
    apply_scrub_privacy_metadata_with_summary(pkg, opts).map(|(report, _)| report)
}
