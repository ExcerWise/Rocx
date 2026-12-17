use super::{
    Arc, CONTENT_TYPE_THEME, CORE_PROP_SPECS, DmlBuilder, DocumentCoreProperties, ElementMeta,
    LifecycleSummary, MAX_THEME_FONT_NAME_LEN, NamespaceBinding, NodeIdAllocator, NodeKind,
    OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, PartId, PrefixTag,
    REL_TYPE_THEME, StoreRejection, StoryScope, TargetMode, ThemeColorSchemeSpec,
    ThemeFontSchemeSpec, WmlBuilder, XmlNamespace, add_relationship, clone_subtree_fresh_ids,
    ensure_part, is_valid_xml_text, map_store_err, part_exists_case_insensitive, push_unique_part,
    relative_from_word_dir, rels_part_for, upsert_settings_element, validate_non_empty_xml,
    wml_flag_element,
};

pub(super) fn default_office_colors() -> ThemeColorSchemeSpec {
    ThemeColorSchemeSpec {
        name: "Office".to_owned(),
        dk1: "000000".to_owned(),
        lt1: "FFFFFF".to_owned(),
        dk2: "44546A".to_owned(),
        lt2: "E7E6E6".to_owned(),
        accent1: "4472C4".to_owned(),
        accent2: "ED7D31".to_owned(),
        accent3: "A5A5A5".to_owned(),
        accent4: "FFC000".to_owned(),
        accent5: "5B9BD5".to_owned(),
        accent6: "70AD47".to_owned(),
        hlink: "0563C1".to_owned(),
        fol_hlink: "954F72".to_owned(),
    }
}

pub(super) fn default_office_fonts() -> ThemeFontSchemeSpec {
    ThemeFontSchemeSpec {
        name: "Office".to_owned(),
        major_latin: "Calibri Light".to_owned(),
        minor_latin: "Calibri".to_owned(),
        major_east_asia: Some(String::new()),
        minor_east_asia: Some(String::new()),
        major_cs: Some(String::new()),
        minor_cs: Some(String::new()),
    }
}

pub(super) fn normalize_hex_rgb6(label: &str, raw: &str) -> Result<String, StoreRejection> {
    let trimmed = raw.trim();
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(hex.to_ascii_uppercase());
    }
    if hex.len() == 3 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        let b = hex.as_bytes();
        let expanded = format!(
            "{0}{0}{1}{1}{2}{2}",
            char::from(b[0]),
            char::from(b[1]),
            char::from(b[2])
        );
        return Ok(expanded.to_ascii_uppercase());
    }
    Err(StoreRejection::InvalidArgs(format!(
        "{label} `{raw}` must be a 6-digit hex RGB color"
    )))
}

pub(super) fn validate_theme_font_name(label: &str, raw: &str) -> Result<String, StoreRejection> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_THEME_FONT_NAME_LEN || !is_valid_xml_text(trimmed)
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "{label} must be 1..={MAX_THEME_FONT_NAME_LEN} valid XML characters"
        )));
    }
    Ok(trimmed.to_owned())
}

pub(super) fn validate_optional_font_name(
    label: &str,
    raw: Option<&str>,
) -> Result<Option<String>, StoreRejection> {
    let Some(v) = raw else {
        return Ok(None);
    };
    let trimmed = v.trim();
    if trimmed.len() > MAX_THEME_FONT_NAME_LEN || !is_valid_xml_text(trimmed) {
        return Err(StoreRejection::InvalidArgs(format!(
            "{label} exceeds {MAX_THEME_FONT_NAME_LEN} chars or contains invalid XML text"
        )));
    }
    Ok(Some(trimmed.to_owned()))
}

pub(super) fn validate_color_scheme_spec(
    spec: &ThemeColorSchemeSpec,
) -> Result<ThemeColorSchemeSpec, StoreRejection> {
    validate_non_empty_xml("colors.name", &spec.name)?;
    Ok(ThemeColorSchemeSpec {
        name: spec.name.trim().to_owned(),
        dk1: normalize_hex_rgb6("colors.dk1", &spec.dk1)?,
        lt1: normalize_hex_rgb6("colors.lt1", &spec.lt1)?,
        dk2: normalize_hex_rgb6("colors.dk2", &spec.dk2)?,
        lt2: normalize_hex_rgb6("colors.lt2", &spec.lt2)?,
        accent1: normalize_hex_rgb6("colors.accent1", &spec.accent1)?,
        accent2: normalize_hex_rgb6("colors.accent2", &spec.accent2)?,
        accent3: normalize_hex_rgb6("colors.accent3", &spec.accent3)?,
        accent4: normalize_hex_rgb6("colors.accent4", &spec.accent4)?,
        accent5: normalize_hex_rgb6("colors.accent5", &spec.accent5)?,
        accent6: normalize_hex_rgb6("colors.accent6", &spec.accent6)?,
        hlink: normalize_hex_rgb6("colors.hlink", &spec.hlink)?,
        fol_hlink: normalize_hex_rgb6("colors.fol_hlink", &spec.fol_hlink)?,
    })
}

pub(super) fn validate_font_scheme_spec(
    spec: &ThemeFontSchemeSpec,
) -> Result<ThemeFontSchemeSpec, StoreRejection> {
    validate_non_empty_xml("fonts.name", &spec.name)?;
    Ok(ThemeFontSchemeSpec {
        name: spec.name.trim().to_owned(),
        major_latin: validate_theme_font_name("fonts.major_latin", &spec.major_latin)?,
        minor_latin: validate_theme_font_name("fonts.minor_latin", &spec.minor_latin)?,
        major_east_asia: validate_optional_font_name(
            "fonts.major_east_asia",
            spec.major_east_asia.as_deref(),
        )?,
        minor_east_asia: validate_optional_font_name(
            "fonts.minor_east_asia",
            spec.minor_east_asia.as_deref(),
        )?,
        major_cs: validate_optional_font_name("fonts.major_cs", spec.major_cs.as_deref())?,
        minor_cs: validate_optional_font_name("fonts.minor_cs", spec.minor_cs.as_deref())?,
    })
}

pub(super) fn is_dml(elem: &OoxmlElement, local: &str) -> bool {
    elem.namespace == XmlNamespace::DrawingMl && elem.local_name.as_ref() == local
}

pub(super) fn build_clr_scheme_elem(
    spec: &ThemeColorSchemeSpec,
    existing: Option<&OoxmlElement>,
    builder: &DmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let slots: [(&str, &str); 12] = [
        ("dk1", &spec.dk1),
        ("lt1", &spec.lt1),
        ("dk2", &spec.dk2),
        ("lt2", &spec.lt2),
        ("accent1", &spec.accent1),
        ("accent2", &spec.accent2),
        ("accent3", &spec.accent3),
        ("accent4", &spec.accent4),
        ("accent5", &spec.accent5),
        ("accent6", &spec.accent6),
        ("hlink", &spec.hlink),
        ("folHlink", &spec.fol_hlink),
    ];
    let mut children: Vec<OoxmlNode> = slots
        .into_iter()
        .map(|(slot_name, hex)| {
            let srgb = builder.elem(
                alloc,
                "srgbClr",
                vec![OoxmlAttribute::unprefixed("val", hex)],
                Vec::new(),
            );
            OoxmlNode::Element(builder.elem(
                alloc,
                slot_name,
                Vec::new(),
                vec![OoxmlNode::Element(srgb)],
            ))
        })
        .collect();
    if let Some(prev) = existing {
        for node in &prev.children {
            if let Some(ce) = node.as_element()
                && !matches!(
                    ce.local_name.as_ref(),
                    "dk1"
                        | "lt1"
                        | "dk2"
                        | "lt2"
                        | "accent1"
                        | "accent2"
                        | "accent3"
                        | "accent4"
                        | "accent5"
                        | "accent6"
                        | "hlink"
                        | "folHlink"
                )
            {
                children.push(OoxmlNode::Element(clone_subtree_fresh_ids(ce, alloc)));
            }
        }
    }
    builder.elem(
        alloc,
        "clrScheme",
        vec![OoxmlAttribute::unprefixed("name", spec.name.as_str())],
        children,
    )
}

pub(super) fn build_font_collection_elem(
    local: &str,
    latin: &str,
    ea: Option<&str>,
    cs: Option<&str>,
    existing: Option<&OoxmlElement>,
    builder: &DmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let existing_attr = |child_name: &str| -> String {
        existing
            .and_then(|p| {
                p.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|e| is_dml(e, child_name))
            })
            .and_then(|e| e.attr(&XmlNamespace::None, "typeface"))
            .unwrap_or("")
            .to_owned()
    };
    let ea_val = ea.map_or_else(|| existing_attr("ea"), str::to_owned);
    let cs_val = cs.map_or_else(|| existing_attr("cs"), str::to_owned);

    let mut children = vec![
        OoxmlNode::Element(builder.elem(
            alloc,
            "latin",
            vec![OoxmlAttribute::unprefixed("typeface", latin)],
            Vec::new(),
        )),
        OoxmlNode::Element(builder.elem(
            alloc,
            "ea",
            vec![OoxmlAttribute::unprefixed("typeface", ea_val)],
            Vec::new(),
        )),
        OoxmlNode::Element(builder.elem(
            alloc,
            "cs",
            vec![OoxmlAttribute::unprefixed("typeface", cs_val)],
            Vec::new(),
        )),
    ];
    if let Some(prev) = existing {
        for node in &prev.children {
            if let Some(ce) = node.as_element()
                && !(ce.namespace == XmlNamespace::DrawingMl
                    && matches!(ce.local_name.as_ref(), "latin" | "ea" | "cs"))
            {
                children.push(OoxmlNode::Element(clone_subtree_fresh_ids(ce, alloc)));
            }
        }
    }
    builder.elem(alloc, local, Vec::new(), children)
}

pub(super) fn build_font_scheme_elem(
    spec: &ThemeFontSchemeSpec,
    existing: Option<&OoxmlElement>,
    builder: &DmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let existing_major = existing.and_then(|p| {
        p.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| is_dml(e, "majorFont"))
    });
    let existing_minor = existing.and_then(|p| {
        p.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| is_dml(e, "minorFont"))
    });
    let mut children = vec![
        OoxmlNode::Element(build_font_collection_elem(
            "majorFont",
            &spec.major_latin,
            spec.major_east_asia.as_deref(),
            spec.major_cs.as_deref(),
            existing_major.map(Arc::as_ref),
            builder,
            alloc,
        )),
        OoxmlNode::Element(build_font_collection_elem(
            "minorFont",
            &spec.minor_latin,
            spec.minor_east_asia.as_deref(),
            spec.minor_cs.as_deref(),
            existing_minor.map(Arc::as_ref),
            builder,
            alloc,
        )),
    ];
    if let Some(prev) = existing {
        for node in &prev.children {
            if let Some(ce) = node.as_element()
                && !(ce.namespace == XmlNamespace::DrawingMl
                    && matches!(ce.local_name.as_ref(), "majorFont" | "minorFont"))
            {
                children.push(OoxmlNode::Element(clone_subtree_fresh_ids(ce, alloc)));
            }
        }
    }
    builder.elem(
        alloc,
        "fontScheme",
        vec![OoxmlAttribute::unprefixed("name", spec.name.as_str())],
        children,
    )
}

pub(super) fn build_default_fmt_scheme(
    builder: &DmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let lists = [
        "fillStyleLst",
        "lnStyleLst",
        "effectStyleLst",
        "bgFillStyleLst",
    ];
    let children = lists
        .into_iter()
        .map(|name| OoxmlNode::Element(builder.elem(alloc, name, Vec::new(), Vec::new())))
        .collect();
    builder.elem(
        alloc,
        "fmtScheme",
        vec![OoxmlAttribute::unprefixed("name", "Office")],
        children,
    )
}

pub(super) fn update_theme_elements(
    existing_te: Option<&OoxmlElement>,
    colors: Option<&ThemeColorSchemeSpec>,
    fonts: Option<&ThemeFontSchemeSpec>,
    builder: &DmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let existing_clr = existing_te.and_then(|te| {
        te.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| is_dml(e, "clrScheme"))
    });
    let existing_font = existing_te.and_then(|te| {
        te.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| is_dml(e, "fontScheme"))
    });
    let next_clr = if let Some(spec) = colors {
        build_clr_scheme_elem(spec, existing_clr.map(Arc::as_ref), builder, alloc)
    } else if let Some(prev) = existing_clr {
        clone_subtree_fresh_ids(prev, alloc)
    } else {
        build_clr_scheme_elem(&default_office_colors(), None, builder, alloc)
    };
    let next_font = if let Some(spec) = fonts {
        build_font_scheme_elem(spec, existing_font.map(Arc::as_ref), builder, alloc)
    } else if let Some(prev) = existing_font {
        clone_subtree_fresh_ids(prev, alloc)
    } else {
        build_font_scheme_elem(&default_office_fonts(), None, builder, alloc)
    };

    let mut trailing = Vec::new();
    let mut saw_fmt_scheme = false;
    if let Some(te) = existing_te {
        for node in &te.children {
            if let Some(ce) = node.as_element() {
                if is_dml(ce, "clrScheme") || is_dml(ce, "fontScheme") {
                    continue;
                }
                if is_dml(ce, "fmtScheme") {
                    saw_fmt_scheme = true;
                }
                trailing.push(OoxmlNode::Element(clone_subtree_fresh_ids(ce, alloc)));
            }
        }
    }
    if !saw_fmt_scheme {
        trailing.insert(
            0,
            OoxmlNode::Element(build_default_fmt_scheme(builder, alloc)),
        );
    }

    let mut children = Vec::with_capacity(2 + trailing.len());
    children.push(OoxmlNode::Element(next_clr));
    children.push(OoxmlNode::Element(next_font));
    children.extend(trailing);
    builder.elem(alloc, "themeElements", Vec::new(), children)
}

pub(super) fn upsert_theme_root(
    existing_part: Option<&OoxmlPart>,
    part_id: PartId,
    name: Option<&str>,
    colors: Option<&ThemeColorSchemeSpec>,
    fonts: Option<&ThemeFontSchemeSpec>,
) -> OoxmlPart {
    let builder = existing_part.map_or(
        DmlBuilder {
            prefix_tag: PrefixTag::A,
            custom_prefix: None,
        },
        DmlBuilder::for_part,
    );
    let mut alloc = NodeIdAllocator::new();
    let existing_root = existing_part.map(|p| p.root.as_ref());
    let existing_te = existing_root.and_then(|r| {
        r.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| is_dml(e, "themeElements"))
    });
    let next_te = update_theme_elements(
        existing_te.map(Arc::as_ref),
        colors,
        fonts,
        &builder,
        &mut alloc,
    );

    let mut children = vec![OoxmlNode::Element(next_te)];
    if let Some(root) = existing_root {
        for node in &root.children {
            if let Some(ce) = node.as_element()
                && !is_dml(ce, "themeElements")
            {
                children.push(OoxmlNode::Element(clone_subtree_fresh_ids(ce, &mut alloc)));
            }
        }
    }

    let mut attrs: Vec<OoxmlAttribute> = existing_root
        .map(|r| {
            r.attributes
                .iter()
                .filter(|a| !(a.namespace == XmlNamespace::None && a.local_name.as_ref() == "name"))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    let theme_name = name.map(str::to_owned).or_else(|| {
        existing_root
            .and_then(|r| r.attr(&XmlNamespace::None, "name"))
            .map(str::to_owned)
    });
    attrs.push(OoxmlAttribute::unprefixed(
        "name",
        theme_name.as_deref().unwrap_or("Office Theme"),
    ));

    let bindings: Arc<[NamespaceBinding]> = existing_root.map_or_else(
        || {
            Arc::from(vec![NamespaceBinding {
                prefix: "a".to_owned(),
                namespace: XmlNamespace::DrawingMl,
            }])
        },
        |r| Arc::from(r.namespace_bindings()),
    );
    let root = Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: builder.prefix_tag,
        namespace: XmlNamespace::DrawingMl,
        local_name: Arc::from("theme"),
        meta: ElementMeta::from_parts(builder.custom_prefix, bindings),
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    });
    OoxmlPart {
        part_id,
        content_type: CONTENT_TYPE_THEME.to_owned(),
        root,
    }
}

pub(super) fn resolve_target_theme_part(
    pkg: &OoxmlPackage,
) -> Result<(PartId, bool), StoreRejection> {
    let main_id = pkg.main_part_id();
    for rel in pkg.relationships().for_owner(Some(main_id)) {
        if rel.rel_type == REL_TYPE_THEME
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && pkg.part(target).is_some()
        {
            return Ok((target.clone(), true));
        }
    }
    let default_id = PartId::new("word/theme/theme1.xml")
        .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
    if pkg.part(&default_id).is_some() {
        return Ok((default_id, false));
    }
    if part_exists_case_insensitive(pkg, default_id.as_str()) {
        return Err(StoreRejection::InvalidOperation(
            "word/theme/theme1.xml exists as non-XML raw part".to_owned(),
        ));
    }
    Ok((default_id, false))
}

pub(super) fn apply_theme(
    pkg: &mut OoxmlPackage,
    name: Option<&str>,
    colors: Option<&ThemeColorSchemeSpec>,
    fonts: Option<&ThemeFontSchemeSpec>,
) -> Result<LifecycleSummary, StoreRejection> {
    if name.is_none() && colors.is_none() && fonts.is_none() {
        return Err(StoreRejection::InvalidArgs(
            "ApplyTheme requires at least one of name, colors, or fonts".to_owned(),
        ));
    }
    let clean_name = match name {
        Some(n) => {
            validate_non_empty_xml("theme.name", n)?;
            Some(n.trim().to_owned())
        }
        None => None,
    };
    let clean_colors = colors.map(validate_color_scheme_spec).transpose()?;
    let clean_fonts = fonts.map(validate_font_scheme_spec).transpose()?;

    let main_id = pkg.main_part_id().clone();
    let (theme_part_id, has_rel) = resolve_target_theme_part(pkg)?;
    let existing = pkg.part(&theme_part_id).cloned();
    let updated = upsert_theme_root(
        existing.as_ref(),
        theme_part_id.clone(),
        clean_name.as_deref(),
        clean_colors.as_ref(),
        clean_fonts.as_ref(),
    );
    ensure_part(pkg, updated).map_err(map_store_err)?;

    let mut touched = vec![theme_part_id.clone()];
    if !has_rel {
        let rel_target = relative_from_word_dir(&theme_part_id);
        add_relationship(
            pkg,
            Some(&main_id),
            REL_TYPE_THEME,
            &rel_target,
            TargetMode::Internal,
        )
        .map_err(map_store_err)?;
        if let Ok(doc_rels) = rels_part_for(Some(&main_id)) {
            push_unique_part(&mut touched, doc_rels);
        }
    }

    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: touched,
    })
}

pub(super) fn push_settings_outcome_parts(
    touched: &mut Vec<PartId>,
    outcome: crate::package_edit::SettingsEditOutcome,
) {
    if let Some(sp) = outcome.settings_part_id {
        push_unique_part(touched, sp);
    }
    if let Some(rp) = outcome.rels_part_id {
        push_unique_part(touched, rp);
    }
}

pub(super) fn apply_set_mirror_margins(
    pkg: &mut OoxmlPackage,
    enabled: bool,
) -> Result<LifecycleSummary, StoreRejection> {
    let elem = enabled.then(|| wml_flag_element("mirrorMargins"));
    let outcome = upsert_settings_element(pkg, "mirrorMargins", elem).map_err(map_store_err)?;
    let mut touched = Vec::new();
    push_settings_outcome_parts(&mut touched, outcome);
    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: touched,
    })
}

pub(super) fn apply_set_page_background(
    pkg: &mut OoxmlPackage,
    color_hex: Option<&str>,
) -> Result<LifecycleSummary, StoreRejection> {
    let normalized = color_hex
        .map(|raw| normalize_hex_rgb6("background.color", raw))
        .transpose()?;
    let main_snapshot = pkg.main_part().clone();
    let prev_bg_id = main_snapshot
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("background"))
        .map(|e| e.id);

    let mut touched = Vec::new();
    let mut dirty = Vec::new();
    let mut created = Vec::new();
    let mut deleted = Vec::new();

    if normalized.is_some() || prev_bg_id.is_some() {
        let mut alloc = NodeIdAllocator::from_part(&main_snapshot);
        let builder = WmlBuilder::for_part(&main_snapshot);
        let mut children: Vec<OoxmlNode> = main_snapshot
            .root
            .children
            .iter()
            .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("background")))
            .cloned()
            .collect();
        if let Some(hex) = normalized.as_deref() {
            let bg_id = alloc.alloc();
            let bg = builder.generic_wml(
                bg_id,
                "background",
                vec![builder.attr("color", hex)],
                Vec::new(),
            );
            let insert_at = children
                .iter()
                .position(|n| n.as_element().is_some_and(|e| e.is_wml("body")))
                .unwrap_or(children.len());
            children.insert(insert_at, OoxmlNode::Element(bg));
            dirty.push(main_snapshot.root.id);
            if let Some(old_id) = prev_bg_id {
                deleted.push(old_id);
            }
            created.push(bg_id);
        } else if let Some(old_id) = prev_bg_id {
            dirty.push(main_snapshot.root.id);
            deleted.push(old_id);
        }

        let updated_main = OoxmlPart {
            part_id: main_snapshot.part_id.clone(),
            content_type: main_snapshot.content_type.clone(),
            root: main_snapshot.root.with_children(children),
        };
        ensure_part(pkg, updated_main).map_err(map_store_err)?;
        push_unique_part(&mut touched, main_snapshot.part_id);
    }

    let settings_elem = normalized
        .as_ref()
        .map(|_| wml_flag_element("displayBackgroundShape"));
    let outcome = upsert_settings_element(pkg, "displayBackgroundShape", settings_elem)
        .map_err(map_store_err)?;
    push_settings_outcome_parts(&mut touched, outcome);

    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: dirty,
        created_nodes: created,
        deleted_nodes: deleted,
        touched_parts: touched,
    })
}

pub(super) fn core_prop_values(props: &DocumentCoreProperties) -> [Option<&str>; 9] {
    [
        props.title.as_deref(),
        props.subject.as_deref(),
        props.creator.as_deref(),
        props.keywords.as_deref(),
        props.description.as_deref(),
        props.category.as_deref(),
        props.last_modified_by.as_deref(),
        props.created.as_deref(),
        props.modified.as_deref(),
    ]
}

pub(super) fn core_prop_field_index(elem: &OoxmlElement) -> Option<usize> {
    let ns = elem.namespace.as_str();
    let local = elem.local_name.as_ref();
    CORE_PROP_SPECS
        .iter()
        .position(|&(spec_ns, _, spec_local, _)| ns == spec_ns && local == spec_local)
}

pub(super) fn resolve_root_metadata_part(
    pkg: &OoxmlPackage,
    rel_type: &str,
    default_path: &str,
) -> Option<(PartId, bool)> {
    if let Some(rel) = pkg.relationships().find_by_type(None, rel_type)
        && rel.target_mode == TargetMode::Internal
        && let Some(target) = &rel.resolved_target
    {
        return Some((target.clone(), true));
    }
    PartId::new(default_path)
        .ok()
        .map(|fallback| (fallback, false))
}

pub(super) fn collect_elem_text(elem: &OoxmlElement) -> Option<String> {
    let mut text = String::new();
    for child in &elem.children {
        if let Some(t) = child.as_text() {
            text.push_str(&t.value);
        }
    }
    if text.is_empty() { None } else { Some(text) }
}
