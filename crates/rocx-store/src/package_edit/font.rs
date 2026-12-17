use super::{
    Arc, CONTENT_TYPE_FONT_TABLE, CONTENT_TYPE_ODTTF, CONTENT_TYPE_TTF, CT_FONT_CHILD_SEQUENCE,
    ElementMeta, EmbeddedFontAsset, NamespaceBinding, NodeIdAllocator, NodeKind, OoxmlAttribute,
    OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, OoxmlText, PackageInvariantCode, PartId,
    PrefixTag, REL_TYPE_FONT, REL_TYPE_FONT_TABLE, SettingsEditOutcome, StoreError, TargetMode,
    WmlBuilder, XmlNamespace, add_relationship, ensure_part, ensure_raw_part, ensure_settings_part,
    part_name_key, pkg_err, rels_part_for, remove_part, remove_relationship, settings_part_id,
    settings_schema_insert_index, validate_package_invariants,
};

pub(super) fn subtree_uses_rels_ns(elem: &OoxmlElement) -> bool {
    if elem.namespace == XmlNamespace::Rels
        || elem
            .attributes
            .iter()
            .any(|a| a.namespace == XmlNamespace::Rels)
    {
        return true;
    }
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|c| subtree_uses_rels_ns(c))
}

pub(crate) fn adapt_wml_subtree(
    elem: &OoxmlElement,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    bind_wml_here: bool,
    bind_rels_here: bool,
) -> Arc<OoxmlElement> {
    let children: Vec<OoxmlNode> = elem
        .children
        .iter()
        .map(|c| match c {
            OoxmlNode::Element(ce) => {
                OoxmlNode::Element(adapt_wml_subtree(ce, builder, alloc, false, false))
            }
            OoxmlNode::Text(t) => OoxmlNode::Text(Arc::new(OoxmlText {
                id: alloc.alloc(),
                value: t.value.clone(),
            })),
        })
        .collect();

    let (prefix_tag, custom_prefix) = if elem.namespace == XmlNamespace::Wml {
        (builder.prefix_tag, builder.custom_prefix.clone())
    } else {
        let own_custom = elem.meta.as_deref().and_then(|m| m.custom_prefix.clone());
        (elem.prefix_tag, own_custom)
    };

    let attributes: Vec<OoxmlAttribute> = elem
        .attributes
        .iter()
        .map(|a| {
            if a.namespace == XmlNamespace::Wml {
                builder.attr(&a.local_name, a.value.as_ref())
            } else {
                a.clone()
            }
        })
        .collect();

    let mut bindings = elem.namespace_bindings().to_vec();
    if bind_wml_here
        && builder.needs_wml_binding
        && !bindings
            .iter()
            .any(|b| b.prefix == "w" && b.namespace == XmlNamespace::Wml)
    {
        bindings.push(NamespaceBinding {
            prefix: "w".to_owned(),
            namespace: XmlNamespace::Wml,
        });
    }
    if bind_rels_here
        && !bindings
            .iter()
            .any(|b| b.prefix == "r" && b.namespace == XmlNamespace::Rels)
    {
        bindings.push(NamespaceBinding {
            prefix: "r".to_owned(),
            namespace: XmlNamespace::Rels,
        });
    }

    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: elem.kind,
        prefix_tag,
        namespace: elem.namespace.clone(),
        local_name: Arc::clone(&elem.local_name),
        meta: ElementMeta::from_parts(custom_prefix, Arc::from(bindings)),
        attributes: attributes.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

pub(crate) fn update_settings_element_with<F>(
    pkg: &mut OoxmlPackage,
    local_name: &str,
    mut build: F,
) -> Result<SettingsEditOutcome, StoreError>
where
    F: FnMut(
        &WmlBuilder,
        &mut NodeIdAllocator,
        Option<&Arc<OoxmlElement>>,
    ) -> Option<Arc<OoxmlElement>>,
{
    let main_id = pkg.main_part_id().clone();
    let rels_id = rels_part_for(Some(&main_id))?;
    let prev_rels_root = pkg.part(&rels_id).map(|p| Arc::clone(&p.root));

    let existing_part_id = settings_part_id(pkg);
    if existing_part_id.is_none() {
        let mut temp_alloc = NodeIdAllocator::new();
        let temp_builder = WmlBuilder::for_bindings(&[NamespaceBinding {
            prefix: "w".to_owned(),
            namespace: XmlNamespace::Wml,
        }]);
        let preview = build(&temp_builder, &mut temp_alloc, None);
        if preview.is_none() {
            return Ok(SettingsEditOutcome {
                settings_part_id: None,
                rels_part_id: None,
            });
        }
    }

    let part_id = ensure_settings_part(pkg)?;
    let part = pkg
        .part(&part_id)
        .ok_or_else(|| StoreError::MissingPart(part_id.clone()))?
        .clone();

    let existing_elem = part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml(local_name));
    let builder = WmlBuilder::for_part(&part);
    let mut alloc = NodeIdAllocator::from_part(&part);
    let next_elem = build(&builder, &mut alloc, existing_elem);

    let had_existing = existing_elem.is_some();
    if next_elem.is_none() && !had_existing {
        let rels_changed = pkg.part(&rels_id).is_some_and(|p| {
            prev_rels_root
                .as_ref()
                .is_none_or(|pr| !Arc::ptr_eq(pr, &p.root))
        });
        return Ok(SettingsEditOutcome {
            settings_part_id: None,
            rels_part_id: rels_changed.then_some(rels_id),
        });
    }

    let mut next_root_bindings: Option<Vec<NamespaceBinding>> = None;
    let mut next_children: Vec<OoxmlNode> = part
        .root
        .children
        .iter()
        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml(local_name)))
        .cloned()
        .collect();

    if let Some(elem) = next_elem {
        let root_bindings = part.root.namespace_bindings();
        let has_r_rels = root_bindings
            .iter()
            .any(|b| b.prefix == "r" && b.namespace == XmlNamespace::Rels);
        let has_r_conflict = !has_r_rels && root_bindings.iter().any(|b| b.prefix == "r");
        let uses_rels = subtree_uses_rels_ns(&elem);
        let bind_rels_on_child = uses_rels && has_r_conflict;
        if uses_rels && !has_r_rels && !has_r_conflict {
            let mut bindings = root_bindings.to_vec();
            bindings.push(NamespaceBinding {
                prefix: "r".to_owned(),
                namespace: XmlNamespace::Rels,
            });
            next_root_bindings = Some(bindings);
        }
        let adapted = adapt_wml_subtree(&elem, &builder, &mut alloc, true, bind_rels_on_child);
        let pos = settings_schema_insert_index(&next_children, local_name);
        next_children.insert(pos, OoxmlNode::Element(adapted));
    }

    let next_root = if let Some(bindings) = next_root_bindings {
        let custom_prefix = part
            .root
            .meta
            .as_deref()
            .and_then(|m| m.custom_prefix.clone());
        Arc::new(OoxmlElement {
            id: part.root.id,
            kind: part.root.kind,
            prefix_tag: part.root.prefix_tag,
            namespace: part.root.namespace.clone(),
            local_name: Arc::clone(&part.root.local_name),
            meta: ElementMeta::from_parts(custom_prefix, Arc::from(bindings)),
            attributes: part.root.attributes.clone(),
            children: next_children.into_boxed_slice(),
        })
    } else {
        part.root.with_children(next_children)
    };

    let updated = OoxmlPart {
        part_id: part.part_id.clone(),
        content_type: part.content_type.clone(),
        root: next_root,
    };
    ensure_part(pkg, updated)?;

    let rels_changed = pkg.part(&rels_id).is_some_and(|p| {
        prev_rels_root
            .as_ref()
            .is_none_or(|pr| !Arc::ptr_eq(pr, &p.root))
    });
    Ok(SettingsEditOutcome {
        settings_part_id: Some(part_id),
        rels_part_id: rels_changed.then_some(rels_id),
    })
}

/// Inserts, replaces, or removes a `<w:{local_name}>` child in `word/settings.xml` in `CT_Settings` order.
///
/// Passing `element = None` removes `<w:{local_name}>` if present and is a no-op when
/// `word/settings.xml` does not exist.
pub fn upsert_settings_element(
    pkg: &mut OoxmlPackage,
    local_name: &str,
    element: Option<OoxmlElement>,
) -> Result<SettingsEditOutcome, StoreError> {
    let elem = element.map(Arc::new);
    update_settings_element_with(pkg, local_name, move |_, _, _| elem.clone())
}

pub(super) fn font_child_rank(elem: &OoxmlElement) -> usize {
    if elem.namespace == XmlNamespace::Wml
        && let Some(pos) = CT_FONT_CHILD_SEQUENCE
            .iter()
            .position(|&name| name == elem.local_name.as_ref())
    {
        return pos;
    }
    CT_FONT_CHILD_SEQUENCE.len()
}

pub(super) fn ensure_font_table_part(pkg: &mut OoxmlPackage) -> Result<PartId, StoreError> {
    let main_id = pkg.main_part_id().clone();
    if let Some(rel) = pkg
        .relationships()
        .find_by_type(Some(&main_id), REL_TYPE_FONT_TABLE)
        && rel.target_mode == TargetMode::Internal
        && let Some(target) = &rel.resolved_target
        && pkg.part(target).is_some()
    {
        return Ok(target.clone());
    }
    let font_table_id = PartId::new("word/fontTable.xml").map_err(|err| {
        pkg_err(
            PackageInvariantCode::InvalidPartName,
            format!("invalid fontTable part id: {err}"),
        )
    })?;
    if pkg.part(&font_table_id).is_none() {
        let mut alloc = NodeIdAllocator::new();
        let root = Arc::new(OoxmlElement {
            id: alloc.alloc(),
            kind: NodeKind::Generic,
            prefix_tag: PrefixTag::W,
            namespace: XmlNamespace::Wml,
            local_name: Arc::from("fonts"),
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
        });
        ensure_part(
            pkg,
            OoxmlPart {
                part_id: font_table_id.clone(),
                content_type: CONTENT_TYPE_FONT_TABLE.to_owned(),
                root,
            },
        )?;
    }
    let has_rel = pkg
        .relationships()
        .find_by_type(Some(&main_id), REL_TYPE_FONT_TABLE)
        .is_some();
    if !has_rel {
        add_relationship(
            pkg,
            Some(&main_id),
            REL_TYPE_FONT_TABLE,
            "fontTable.xml",
            TargetMode::Internal,
        )?;
    }
    Ok(font_table_id)
}

pub(super) fn allocate_font_part_id(pkg: &OoxmlPackage, ext: &str) -> Result<PartId, StoreError> {
    for idx in 1..=10_000usize {
        let candidate = format!("word/fonts/font{idx}.{ext}");
        let key = part_name_key(&candidate);
        let used = pkg.parts.keys().any(|k| part_name_key(k.as_str()) == key)
            || pkg
                .raw_parts
                .keys()
                .any(|k| part_name_key(k.as_str()) == key);
        if !used {
            return PartId::new(candidate).map_err(|err| {
                pkg_err(
                    PackageInvariantCode::InvalidPartName,
                    format!("invalid font part name: {err}"),
                )
            });
        }
    }
    Err(pkg_err(
        PackageInvariantCode::InvalidPartName,
        "exhausted embedded font part slots".to_owned(),
    ))
}

pub(super) fn upsert_font_embed_entry(
    font_table: &OoxmlPart,
    asset: &EmbeddedFontAsset,
    rel_id: &str,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> (OoxmlPart, Vec<String>) {
    let slot_local = asset.slot.as_wml_local();
    let mut embed_attrs = vec![OoxmlAttribute::new(
        XmlNamespace::Rels,
        "id",
        Some(Arc::from("r")),
        rel_id.to_owned(),
    )];
    if let Some(key) = asset.font_key_guid.as_deref() {
        embed_attrs.push(builder.attr("fontKey", key));
    }
    if asset.subsetted {
        embed_attrs.push(builder.attr("subsetted", "1"));
    }
    let embed_elem = builder.generic_wml(alloc.alloc(), slot_local, embed_attrs, Vec::new());

    let mut replaced_rids = Vec::new();
    let mut found_family = false;
    let mut next_fonts: Vec<OoxmlNode> = font_table
        .root
        .children
        .iter()
        .map(|node| {
            let Some(font_el) = node.as_element() else {
                return node.clone();
            };
            if !font_el.is_wml("font")
                || !font_el
                    .wml_attr("name")
                    .is_some_and(|n| n.eq_ignore_ascii_case(&asset.family))
            {
                return node.clone();
            }
            found_family = true;
            let mut ch: Vec<OoxmlNode> = Vec::with_capacity(font_el.children.len() + 1);
            for child in &font_el.children {
                if let Some(el) = child.as_element()
                    && el.is_wml(slot_local)
                {
                    if let Some(old_rid) = el.attr(&XmlNamespace::Rels, "id") {
                        replaced_rids.push(old_rid.to_owned());
                    }
                    continue;
                }
                ch.push(child.clone());
            }
            let rank = font_child_rank(&embed_elem);
            let pos = ch
                .iter()
                .position(|c| c.as_element().is_none_or(|e| font_child_rank(e) > rank))
                .unwrap_or(ch.len());
            ch.insert(pos, OoxmlNode::Element(Arc::clone(&embed_elem)));
            OoxmlNode::Element(font_el.with_children(ch))
        })
        .collect();

    if !found_family {
        let new_font = builder.generic_wml(
            alloc.alloc(),
            "font",
            vec![builder.attr("name", asset.family.as_str())],
            vec![OoxmlNode::Element(embed_elem)],
        );
        next_fonts.push(OoxmlNode::Element(new_font));
    }

    let mut bindings = font_table.root.namespace_bindings().to_vec();
    if !bindings.iter().any(|b| b.prefix == "r") {
        bindings.push(NamespaceBinding {
            prefix: "r".to_owned(),
            namespace: XmlNamespace::Rels,
        });
    }
    let custom_prefix = font_table
        .root
        .meta
        .as_deref()
        .and_then(|m| m.custom_prefix.clone());
    let next_root = Arc::new(OoxmlElement {
        id: font_table.root.id,
        kind: font_table.root.kind,
        prefix_tag: font_table.root.prefix_tag,
        namespace: font_table.root.namespace.clone(),
        local_name: Arc::clone(&font_table.root.local_name),
        meta: ElementMeta::from_parts(custom_prefix, Arc::from(bindings)),
        attributes: font_table.root.attributes.clone(),
        children: next_fonts.into_boxed_slice(),
    });
    (
        OoxmlPart {
            part_id: font_table.part_id.clone(),
            content_type: font_table.content_type.clone(),
            root: next_root,
        },
        replaced_rids,
    )
}

pub(super) fn cleanup_replaced_font_rids(
    pkg: &mut OoxmlPackage,
    font_table_id: &PartId,
    replaced_rids: &[String],
    keep_part_id: &PartId,
) -> Result<(), StoreError> {
    let keep_key = part_name_key(keep_part_id.as_str());
    for old_rid in replaced_rids {
        let old_target = pkg
            .relationships()
            .for_owner(Some(font_table_id))
            .iter()
            .find(|r| r.id == *old_rid)
            .and_then(|r| r.resolved_target.clone());
        let _ = remove_relationship(pkg, Some(font_table_id), old_rid)?;
        if let Some(old_part) = old_target {
            let old_key = part_name_key(old_part.as_str());
            if old_key != keep_key
                && !pkg.relationships().all().any(|r| {
                    r.resolved_target
                        .as_ref()
                        .is_some_and(|t| part_name_key(t.as_str()) == old_key)
                })
            {
                let _ = remove_part(pkg, &old_part)?;
            }
        }
    }
    Ok(())
}

/// Writes embedded font payloads (`word/fonts/fontN.odttf`) into `pkg`, updating `word/fontTable.xml`,
/// `word/_rels/fontTable.xml.rels`, `[Content_Types].xml`, and `word/settings.xml` (`embedTrueTypeFonts`).
pub fn write_embedded_fonts_to_package(
    pkg: &mut OoxmlPackage,
    assets: &[EmbeddedFontAsset],
) -> Result<Vec<PartId>, StoreError> {
    if assets.is_empty() {
        return Ok(Vec::new());
    }
    let font_table_id = ensure_font_table_part(pkg)?;
    let mut touched = vec![font_table_id.clone()];
    let mut any_subsetted = false;

    for asset in assets {
        let is_odttf = asset.font_key_guid.is_some();
        let (ext, ct) = if is_odttf {
            ("odttf", CONTENT_TYPE_ODTTF)
        } else {
            ("ttf", CONTENT_TYPE_TTF)
        };
        let font_part_id = allocate_font_part_id(pkg, ext)?;
        ensure_raw_part(pkg, font_part_id.clone(), ct, asset.bytes.clone())?;
        let rel_target = font_part_id
            .as_str()
            .strip_prefix("word/")
            .unwrap_or(font_part_id.as_str());
        let rid = add_relationship(
            pkg,
            Some(&font_table_id),
            REL_TYPE_FONT,
            rel_target,
            TargetMode::Internal,
        )?;
        let cur_ft = pkg
            .part(&font_table_id)
            .ok_or_else(|| {
                pkg_err(
                    PackageInvariantCode::InvalidPartName,
                    "missing fontTable part".to_owned(),
                )
            })?
            .clone();
        let builder = WmlBuilder::for_part(&cur_ft);
        let mut alloc = NodeIdAllocator::from_part(&cur_ft);
        let (updated_ft, replaced_rids) =
            upsert_font_embed_entry(&cur_ft, asset, &rid, &builder, &mut alloc);
        ensure_part(pkg, updated_ft)?;
        cleanup_replaced_font_rids(pkg, &font_table_id, &replaced_rids, &font_part_id)?;
        if !touched.contains(&font_part_id) {
            touched.push(font_part_id);
        }
        any_subsetted |= asset.subsetted;
    }

    let settings_outcome =
        update_settings_element_with(pkg, "embedTrueTypeFonts", |builder, alloc, _| {
            Some(builder.generic_wml(alloc.alloc(), "embedTrueTypeFonts", Vec::new(), Vec::new()))
        })?;
    if let Some(sp) = settings_outcome.settings_part_id
        && !touched.contains(&sp)
    {
        touched.push(sp);
    }
    if any_subsetted {
        let sub_outcome =
            update_settings_element_with(pkg, "saveSubsetFonts", |builder, alloc, _| {
                Some(builder.generic_wml(alloc.alloc(), "saveSubsetFonts", Vec::new(), Vec::new()))
            })?;
        if let Some(sp) = sub_outcome.settings_part_id
            && !touched.contains(&sp)
        {
            touched.push(sp);
        }
    }
    if let Ok(ft_rels) = rels_part_for(Some(&font_table_id))
        && pkg.part(&ft_rels).is_some()
        && !touched.contains(&ft_rels)
    {
        touched.push(ft_rels);
    }
    validate_package_invariants(pkg)?;
    Ok(touched)
}
