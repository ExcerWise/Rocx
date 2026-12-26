use super::{
    Arc, BTreeMap, BTreeSet, LifecycleOp, LifecycleSummary, MAX_LIST_ORDINAL,
    MultilevelListLevelSpec, MultilevelListSpec, NodeId, NodeIdAllocator, NotePropsArgs,
    NumberingDefinitionSummary, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, StoreRejection,
    StoryScope, StyleNumberingLinks, WmlBuilder, apply_create_hf, apply_delete_bib_source,
    apply_delete_hf, apply_delete_note, apply_insert_note, apply_link_to_previous,
    apply_num_pr_updates_to_main, apply_recompute_app_properties_op, apply_set_citation_style,
    apply_set_core_properties, apply_set_custom_properties, apply_set_default_tab_stop,
    apply_set_document_protection, apply_set_hyphenation_settings, apply_set_mail_merge_settings,
    apply_set_mirror_margins, apply_set_note_properties, apply_set_page_background,
    apply_set_paragraph_composer, apply_set_section_furniture_options, apply_set_watermark,
    apply_set_web_settings_op, apply_theme, apply_unlink_from_previous, apply_upsert_bib_source,
    build_multilevel_lvl_element, ensure_numbering_part, ensure_part, find_numbering_part_ref,
    find_ppr, insert_abstract_and_num_in_order, map_store_err, next_unused_wml_id,
    push_unique_part, rels_part_for, resolve_style_num_pr, strip_stale_abstract_style_link,
    upsert_numbering_style_link, upsert_paragraph_style_num_links, validate_multilevel_list_spec,
};

pub(super) fn apply_define_multilevel_list(
    pkg: &mut OoxmlPackage,
    spec: &MultilevelListSpec,
    apply_to_paragraphs: &[NodeId],
    initial_level: u8,
) -> Result<LifecycleSummary, StoreRejection> {
    validate_multilevel_list_spec(spec, initial_level)?;

    let main_id = pkg.main_part_id().clone();
    let rels_id = rels_part_for(Some(&main_id)).map_err(map_store_err)?;
    let prev_rels_root = pkg.part(&rels_id).map(|p| Arc::clone(&p.root));
    let num_part_id = ensure_numbering_part(pkg).map_err(map_store_err)?;
    let num_part = pkg
        .part(&num_part_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();

    let mut touched = vec![num_part_id.clone()];
    if pkg.part(&rels_id).is_some_and(|p| {
        prev_rels_root
            .as_ref()
            .is_none_or(|pr| !Arc::ptr_eq(pr, &p.root))
    }) {
        push_unique_part(&mut touched, rels_id);
    }

    let abs_id = next_unused_wml_id(&num_part, "abstractNum", "abstractNumId", 0);
    let num_id = next_unused_wml_id(&num_part, "num", "numId", 1);
    let abs_id_str = abs_id.to_string();
    let num_id_str = num_id.to_string();

    let mut alloc = NodeIdAllocator::from_part(&num_part);
    let builder = WmlBuilder::for_part(&num_part);

    let mut abs_children = Vec::with_capacity(spec.levels.len() + 3);
    abs_children.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "multiLevelType",
        vec![builder.attr("val", "multilevel")],
        Vec::new(),
    )));
    if let Some(ref name) = spec.name {
        abs_children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "name",
            vec![builder.attr("val", name.as_str())],
            Vec::new(),
        )));
    }
    if let Some(ref style_id) = spec.style_id {
        abs_children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "styleLink",
            vec![builder.attr("val", style_id.as_str())],
            Vec::new(),
        )));
    }
    let mut sorted_levels = spec.levels.clone();
    sorted_levels.sort_by_key(|l| l.ilvl);
    for lvl in &sorted_levels {
        abs_children.push(OoxmlNode::Element(build_multilevel_lvl_element(
            lvl, &builder, &mut alloc,
        )));
    }

    let abstract_num = builder.generic_wml(
        alloc.alloc(),
        "abstractNum",
        vec![builder.attr("abstractNumId", abs_id_str.as_str())],
        abs_children,
    );
    let num_elem = builder.generic_wml(
        alloc.alloc(),
        "num",
        vec![builder.attr("numId", num_id_str.as_str())],
        vec![OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "abstractNumId",
            vec![builder.attr("val", abs_id_str.as_str())],
            Vec::new(),
        ))],
    );
    let base_root = if let Some(ref style_id) = spec.style_id {
        strip_stale_abstract_style_link(&num_part.root, style_id)
    } else {
        Arc::clone(&num_part.root)
    };
    let next_root = insert_abstract_and_num_in_order(&base_root, Some(abstract_num), num_elem);
    ensure_part(
        pkg,
        OoxmlPart {
            part_id: num_part.part_id,
            content_type: num_part.content_type,
            root: next_root,
        },
    )
    .map_err(map_store_err)?;

    if let Some(ref style_id) = spec.style_id {
        let display_name = spec.name.as_deref().unwrap_or(style_id.as_str());
        for p in upsert_numbering_style_link(pkg, style_id, display_name, &num_id_str)? {
            push_unique_part(&mut touched, p);
        }
    }

    let style_links: Vec<(String, u8)> = sorted_levels
        .iter()
        .filter_map(|l| l.linked_style_id.clone().map(|sid| (sid, l.ilvl)))
        .collect();
    if !style_links.is_empty() {
        for p in upsert_paragraph_style_num_links(pkg, &style_links, &num_id_str)? {
            push_unique_part(&mut touched, p);
        }
    }

    let mut updates = BTreeMap::new();
    for &pid in apply_to_paragraphs {
        updates.insert(pid, (num_id_str.clone(), initial_level));
    }
    let mut dirty_nodes = Vec::new();
    apply_num_pr_updates_to_main(pkg, &updates, &mut dirty_nodes, &mut touched)?;

    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes,
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: touched,
    })
}

pub(super) fn collect_paragraphs_in_order<'a>(
    elem: &'a OoxmlElement,
    out: &mut Vec<&'a Arc<OoxmlElement>>,
) {
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            if ce.is_wml("p") {
                out.push(ce);
            } else {
                collect_paragraphs_in_order(ce, out);
            }
        }
    }
}

pub(super) fn paragraph_effective_num_pr(
    pkg: &OoxmlPackage,
    para: &OoxmlElement,
) -> Option<(String, u8)> {
    let ppr = find_ppr(para).map(|(_, p)| p);
    let direct = ppr.and_then(|p| {
        p.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("numPr"))
    });
    let mut direct_ilvl = None;
    if let Some(num_pr) = direct {
        direct_ilvl = num_pr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("ilvl"))
            .and_then(|e| e.wml_attr("val"))
            .and_then(|v| v.parse::<u8>().ok())
            .filter(|&v| v <= 8);
        if let Some(num_id) = num_pr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("numId"))
            .and_then(|e| e.wml_attr("val"))
        {
            if num_id == "0" {
                return None;
            }
            return Some((num_id.to_owned(), direct_ilvl.unwrap_or(0)));
        }
    }
    let p_style = ppr.and_then(|p| {
        p.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("pStyle"))
            .and_then(|e| e.wml_attr("val"))
    })?;
    let (style_num_id, style_ilvl) = resolve_style_num_pr(pkg, p_style)?;
    Some((style_num_id, direct_ilvl.unwrap_or(style_ilvl)))
}

pub(super) fn build_num_to_abstract_map(num_part: &OoxmlPart) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for node in &num_part.root.children {
        if let Some(elem) = node.as_element()
            && elem.is_wml("num")
            && let Some(num_id) = elem.wml_attr("numId")
            && let Some(abs_id) = elem
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("abstractNumId"))
                .and_then(|e| e.wml_attr("val"))
        {
            out.insert(num_id.to_owned(), abs_id.to_owned());
        }
    }
    out
}

pub(super) fn resolve_effective_abstract_id(
    pkg: &OoxmlPackage,
    num_part: &OoxmlPart,
    num_to_abs: &BTreeMap<String, String>,
    num_id: &str,
) -> Option<String> {
    let mut current_abs = num_to_abs.get(num_id)?.clone();
    let mut visited = BTreeSet::new();
    for _ in 0..8 {
        if !visited.insert(current_abs.clone()) {
            return None;
        }
        let abs_elem = num_part
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| {
                e.is_wml("abstractNum") && e.wml_attr("abstractNumId") == Some(&current_abs)
            })?;
        let link = abs_elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("numStyleLink"))
            .and_then(|e| e.wml_attr("val"));
        let Some(style_id) = link else {
            return Some(current_abs);
        };
        let (linked_num_id, _) = resolve_style_num_pr(pkg, style_id)?;
        current_abs = num_to_abs.get(&linked_num_id)?.clone();
    }
    None
}

pub(super) fn apply_set_list_numbering_value(
    pkg: &mut OoxmlPackage,
    paragraph_id: NodeId,
    restart: bool,
    start_value: u32,
) -> Result<LifecycleSummary, StoreRejection> {
    if restart && start_value > MAX_LIST_ORDINAL {
        return Err(StoreRejection::InvalidArgs(format!(
            "start_value {start_value} exceeds maximum {MAX_LIST_ORDINAL}"
        )));
    }
    let num_part = find_numbering_part_ref(pkg)
        .ok_or_else(|| {
            StoreRejection::InvalidOperation("document has no numbering.xml".to_owned())
        })?
        .clone();
    let num_to_abs = build_num_to_abstract_map(&num_part);

    let main_part = pkg.main_part().clone();
    let mut paras = Vec::new();
    collect_paragraphs_in_order(&main_part.root, &mut paras);
    let target_idx = paras
        .iter()
        .position(|p| p.id == paragraph_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let (old_num_id, target_ilvl) =
        paragraph_effective_num_pr(pkg, paras[target_idx]).ok_or_else(|| {
            StoreRejection::InvalidOperation("paragraph is not part of a numbered list".to_owned())
        })?;
    let target_abs = resolve_effective_abstract_id(pkg, &num_part, &num_to_abs, &old_num_id)
        .ok_or_else(|| {
            StoreRejection::InvalidOperation(format!(
                "numbering definition for numId `{old_num_id}` is missing"
            ))
        })?;

    let mut touched = Vec::new();
    let new_num_id = if restart {
        let minted = next_unused_wml_id(&num_part, "num", "numId", 1).to_string();
        let mut alloc = NodeIdAllocator::from_part(&num_part);
        let builder = WmlBuilder::for_part(&num_part);
        let lvl_override = builder.generic_wml(
            alloc.alloc(),
            "lvlOverride",
            vec![builder.attr("ilvl", target_ilvl.to_string())],
            vec![OoxmlNode::Element(builder.generic_wml(
                alloc.alloc(),
                "startOverride",
                vec![builder.attr("val", start_value.to_string())],
                Vec::new(),
            ))],
        );
        let num_elem = builder.generic_wml(
            alloc.alloc(),
            "num",
            vec![builder.attr("numId", minted.as_str())],
            vec![
                OoxmlNode::Element(builder.generic_wml(
                    alloc.alloc(),
                    "abstractNumId",
                    vec![builder.attr("val", target_abs.as_str())],
                    Vec::new(),
                )),
                OoxmlNode::Element(lvl_override),
            ],
        );
        let next_root = insert_abstract_and_num_in_order(&num_part.root, None, num_elem);
        let num_part_id = num_part.part_id.clone();
        ensure_part(
            pkg,
            OoxmlPart {
                part_id: num_part.part_id,
                content_type: num_part.content_type,
                root: next_root,
            },
        )
        .map_err(map_store_err)?;
        push_unique_part(&mut touched, num_part_id);
        minted
    } else {
        let prev_match = paras[..target_idx].iter().rev().find_map(|p| {
            let (nid, _) = paragraph_effective_num_pr(pkg, p)?;
            let abs = resolve_effective_abstract_id(pkg, &num_part, &num_to_abs, &nid)?;
            (abs == target_abs).then_some(nid)
        });
        prev_match.ok_or_else(|| {
            StoreRejection::InvalidOperation(
                "no preceding list sharing the same numbering definition to continue from"
                    .to_owned(),
            )
        })?
    };

    let mut updates = BTreeMap::new();
    if restart || new_num_id != old_num_id {
        updates.insert(paragraph_id, (new_num_id.clone(), target_ilvl));
        for p in &paras[target_idx + 1..] {
            let Some((nid, ilvl)) = paragraph_effective_num_pr(pkg, p) else {
                break;
            };
            if nid != old_num_id {
                break;
            }
            updates.insert(p.id, (new_num_id.clone(), ilvl));
        }
    }
    let mut dirty_nodes = Vec::new();
    apply_num_pr_updates_to_main(pkg, &updates, &mut dirty_nodes, &mut touched)?;

    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes,
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: touched,
    })
}

pub(super) fn parse_lvl_summary(elem: &OoxmlElement) -> Option<MultilevelListLevelSpec> {
    let ilvl = elem
        .wml_attr("ilvl")
        .and_then(|v| v.parse::<u8>().ok())
        .filter(|&v| v <= 8)?;
    let child_attr = |local: &str, attr: &str| -> Option<&str> {
        elem.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml(local))
            .and_then(|e| e.wml_attr(attr))
    };
    let start = child_attr("start", "val")
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(1);
    let num_fmt = child_attr("numFmt", "val").unwrap_or("decimal").to_owned();
    let custom_format = child_attr("numFmt", "format")
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let lvl_text = child_attr("lvlText", "val").unwrap_or("").to_owned();
    let lvl_jc = child_attr("lvlJc", "val").unwrap_or("left").to_owned();
    let suff = child_attr("suff", "val").unwrap_or("tab").to_owned();
    let is_lgl = elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|e| e.is_wml("isLgl") && e.wml_attr("val").is_none_or(|v| v != "0" && v != "false"));
    let lvl_restart = child_attr("lvlRestart", "val").and_then(|v| v.parse::<u8>().ok());
    let linked_style_id = child_attr("pStyle", "val").map(str::to_owned);
    let ind = find_ppr(elem).and_then(|(_, ppr)| {
        ppr.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("ind"))
    });
    let indent_left_twips = ind
        .and_then(|i| i.wml_attr("left").or_else(|| i.wml_attr("start")))
        .and_then(|v| v.parse::<i32>().ok())
        .unwrap_or(0);
    let hanging_twips = ind
        .and_then(|i| i.wml_attr("hanging"))
        .and_then(|v| v.parse::<i32>().ok())
        .unwrap_or(0);
    Some(MultilevelListLevelSpec {
        ilvl,
        start,
        num_fmt,
        custom_format,
        lvl_text,
        lvl_jc,
        suff,
        is_lgl,
        lvl_restart,
        linked_style_id,
        indent_left_twips,
        hanging_twips,
    })
}

pub(super) fn collect_style_numbering_links(pkg: &OoxmlPackage) -> StyleNumberingLinks {
    let mut num_style_by_num_id = BTreeMap::new();
    let mut para_links_by_num_id: BTreeMap<String, Vec<(u8, String)>> = BTreeMap::new();
    let Some(styles_part) = crate::styles::model::styles_part(pkg) else {
        return StyleNumberingLinks {
            num_style_by_num_id,
            para_links_by_num_id,
        };
    };
    for node in &styles_part.root.children {
        let Some(style_elem) = node.as_element().filter(|e| e.is_wml("style")) else {
            continue;
        };
        let Some(style_id) = style_elem.wml_attr("styleId") else {
            continue;
        };
        let style_type = style_elem.wml_attr("type").unwrap_or("paragraph");
        let Some((_, ppr)) = find_ppr(style_elem) else {
            continue;
        };
        let Some(num_pr) = ppr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("numPr"))
        else {
            continue;
        };
        let Some(num_id) = num_pr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("numId"))
            .and_then(|e| e.wml_attr("val"))
            .filter(|&v| v != "0")
        else {
            continue;
        };
        if style_type == "numbering" {
            num_style_by_num_id
                .entry(num_id.to_owned())
                .or_insert_with(|| style_id.to_owned());
        } else if style_type == "paragraph" {
            let ilvl = num_pr
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("ilvl"))
                .and_then(|e| e.wml_attr("val"))
                .and_then(|v| v.parse::<u8>().ok())
                .filter(|&v| v <= 8)
                .unwrap_or(0);
            para_links_by_num_id
                .entry(num_id.to_owned())
                .or_default()
                .push((ilvl, style_id.to_owned()));
        }
    }
    StyleNumberingLinks {
        num_style_by_num_id,
        para_links_by_num_id,
    }
}

/// Lists all `<w:num>` / `<w:abstractNum>` numbering definitions and linked list/paragraph styles.
#[must_use]
pub fn list_numbering_definitions(pkg: &OoxmlPackage) -> Vec<NumberingDefinitionSummary> {
    let Some(num_part) = find_numbering_part_ref(pkg) else {
        return Vec::new();
    };
    struct ParsedAbs {
        name: Option<String>,
        style_link: Option<String>,
        multi_level_type: Option<String>,
        levels: Vec<MultilevelListLevelSpec>,
    }
    let mut abstracts: BTreeMap<String, ParsedAbs> = BTreeMap::new();
    for node in &num_part.root.children {
        let Some(elem) = node.as_element().filter(|e| e.is_wml("abstractNum")) else {
            continue;
        };
        let Some(abs_id) = elem.wml_attr("abstractNumId") else {
            continue;
        };
        let child_val = |local: &str| -> Option<String> {
            elem.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml(local))
                .and_then(|e| e.wml_attr("val"))
                .map(str::to_owned)
        };
        let mut levels: Vec<MultilevelListLevelSpec> = elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.is_wml("lvl"))
            .filter_map(|e| parse_lvl_summary(e))
            .collect();
        levels.sort_by_key(|l| l.ilvl);
        abstracts.insert(
            abs_id.to_owned(),
            ParsedAbs {
                name: child_val("name"),
                style_link: child_val("styleLink").or_else(|| child_val("numStyleLink")),
                multi_level_type: child_val("multiLevelType"),
                levels,
            },
        );
    }

    let style_links = collect_style_numbering_links(pkg);
    let claimed_style_ids: BTreeSet<&str> = style_links
        .num_style_by_num_id
        .values()
        .map(String::as_str)
        .collect();
    let mut out = Vec::new();
    for node in &num_part.root.children {
        let Some(elem) = node.as_element().filter(|e| e.is_wml("num")) else {
            continue;
        };
        let Some(num_id) = elem.wml_attr("numId") else {
            continue;
        };
        let Some(abs_id) = elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("abstractNumId"))
            .and_then(|e| e.wml_attr("val"))
        else {
            continue;
        };
        let has_lvl_override = elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.is_wml("lvlOverride"));
        let abs = abstracts.get(abs_id);
        let style_id = style_links
            .num_style_by_num_id
            .get(num_id)
            .cloned()
            .or_else(|| {
                if has_lvl_override {
                    return None;
                }
                abs.and_then(|a| a.style_link.as_ref())
                    .filter(|sid| !claimed_style_ids.contains(sid.as_str()))
                    .cloned()
            });
        let mut linked_styles: Vec<(u8, String)> = abs
            .map(|a| {
                a.levels
                    .iter()
                    .filter_map(|l| l.linked_style_id.clone().map(|s| (l.ilvl, s)))
                    .collect()
            })
            .unwrap_or_default();
        if let Some(para_links) = style_links.para_links_by_num_id.get(num_id) {
            for link in para_links {
                if !linked_styles.contains(link) {
                    linked_styles.push(link.clone());
                }
            }
        }
        linked_styles.sort();
        out.push(NumberingDefinitionSummary {
            num_id: num_id.to_owned(),
            abstract_num_id: abs_id.to_owned(),
            name: abs.and_then(|a| a.name.clone()),
            style_id,
            multi_level_type: abs.and_then(|a| a.multi_level_type.clone()),
            levels: abs.map(|a| a.levels.clone()).unwrap_or_default(),
            linked_styles,
        });
    }
    out
}

pub(crate) fn apply_lifecycle_op(
    pkg: &mut OoxmlPackage,
    op: &LifecycleOp,
) -> Result<LifecycleSummary, StoreRejection> {
    match op {
        LifecycleOp::CreateHeaderFooter {
            section_index,
            kind,
            hf_type,
        } => apply_create_hf(pkg, *section_index, *kind, *hf_type),
        LifecycleOp::DeleteHeaderFooter {
            section_index,
            kind,
            hf_type,
        } => apply_delete_hf(pkg, *section_index, *kind, *hf_type),
        LifecycleOp::LinkToPrevious {
            section_index,
            kind,
            hf_type,
        } => apply_link_to_previous(pkg, *section_index, *kind, *hf_type),
        LifecycleOp::UnlinkFromPrevious {
            section_index,
            kind,
            hf_type,
        } => apply_unlink_from_previous(pkg, *section_index, *kind, *hf_type),
        LifecycleOp::SetSectionFurnitureOptions {
            even_and_odd_headers,
            different_first_page,
            section_index,
        } => apply_set_section_furniture_options(
            pkg,
            *even_and_odd_headers,
            *different_first_page,
            *section_index,
        ),
        LifecycleOp::SetWatermark {
            spec,
            section_index,
        } => apply_set_watermark(pkg, spec, *section_index),
        LifecycleOp::SetDocumentProtection {
            edit,
            enforced,
            formatting_restrictions,
        } => apply_set_document_protection(pkg, *edit, *enforced, *formatting_restrictions),
        LifecycleOp::InsertNote {
            note_kind,
            paragraph_id,
            offset,
            text,
        } => apply_insert_note(pkg, *note_kind, *paragraph_id, *offset, text),
        LifecycleOp::DeleteNote { note_kind, note_id } => {
            apply_delete_note(pkg, *note_kind, *note_id)
        }
        LifecycleOp::SetNoteProperties {
            note_kind,
            section_index,
            position,
            number_format,
            start_at,
            restart,
        } => apply_set_note_properties(
            pkg,
            NotePropsArgs {
                note_kind: *note_kind,
                section_index: *section_index,
                position: *position,
                number_format: *number_format,
                start_at: *start_at,
                restart: *restart,
            },
        ),
        LifecycleOp::ApplyTheme {
            name,
            colors,
            fonts,
        } => apply_theme(pkg, name.as_deref(), colors.as_deref(), fonts.as_deref()),
        LifecycleOp::SetMirrorMargins(enabled) => apply_set_mirror_margins(pkg, *enabled),
        LifecycleOp::SetPageBackground { color_hex } => {
            apply_set_page_background(pkg, color_hex.as_deref())
        }
        LifecycleOp::SetCoreProperties(props) => apply_set_core_properties(pkg, props),
        LifecycleOp::SetCustomProperties(props) => apply_set_custom_properties(pkg, props),
        LifecycleOp::SetZoteroDocumentPrefs(prefs) => {
            crate::zotero_prefs::apply_set_zotero_document_prefs(pkg, prefs.as_ref())
        }
        LifecycleOp::SetParagraphComposer(mode) => apply_set_paragraph_composer(pkg, *mode),
        LifecycleOp::SetDefaultTabStop { twips } => apply_set_default_tab_stop(pkg, *twips),
        LifecycleOp::SetHyphenationSettings(settings) => {
            apply_set_hyphenation_settings(pkg, *settings)
        }
        LifecycleOp::SetMailMergeSettings(settings) => {
            apply_set_mail_merge_settings(pkg, settings.as_deref())
        }
        LifecycleOp::DefineMultilevelList {
            spec,
            apply_to_paragraphs,
            initial_level,
        } => apply_define_multilevel_list(pkg, spec, apply_to_paragraphs, *initial_level),
        LifecycleOp::SetListNumberingValue {
            paragraph_id,
            restart,
            start_value,
        } => apply_set_list_numbering_value(pkg, *paragraph_id, *restart, *start_value),
        LifecycleOp::UpsertBibSource { source } => apply_upsert_bib_source(pkg, source),
        LifecycleOp::DeleteBibSource { tag } => apply_delete_bib_source(pkg, tag),
        LifecycleOp::SetCitationStyle { style } => apply_set_citation_style(pkg, *style),
        LifecycleOp::InsertSubDocument {
            insert_after_block_id,
            target_path,
        } => crate::master_doc::apply_insert_subdocument(pkg, *insert_after_block_id, target_path),
        LifecycleOp::RemoveSubDocument { rel_id } => {
            crate::master_doc::apply_remove_subdocument(pkg, rel_id)
        }
        LifecycleOp::ReorderSubDocuments { rel_ids } => {
            crate::master_doc::apply_reorder_subdocuments(pkg, rel_ids)
        }
        LifecycleOp::ReplaceSubDocumentWithBlocks {
            rel_id,
            subdoc_package,
            insert_section_break,
        } => crate::master_doc::apply_replace_subdocument_with_blocks(
            pkg,
            rel_id,
            subdoc_package,
            *insert_section_break,
        ),
        LifecycleOp::ScrubPrivacyMetadata(opts) => {
            crate::ops::privacy::apply_scrub_privacy_metadata_with_summary(pkg, opts)
                .map(|(_, summary)| summary)
        }
        LifecycleOp::RecomputeAppProperties {
            page_count,
            line_count,
        } => apply_recompute_app_properties_op(pkg, *page_count, *line_count),
        LifecycleOp::SetWebSettings(spec) => apply_set_web_settings_op(pkg, spec),
    }
}
