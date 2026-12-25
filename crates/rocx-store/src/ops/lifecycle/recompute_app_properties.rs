use super::{
    APP_PROPS_NS, AppPropertiesSummary, Arc, BibSource, CONTENT_TYPE_EXTENDED_PROPERTIES,
    CONTENT_TYPE_WEB_SETTINGS, CitationStyle, DocStatsAccumulator, ElementMeta, LifecycleSummary,
    MAX_BIB_SOURCES, MAX_TWIPS_SIGNED, MAX_WEB_DIV_COUNT, MAX_WEB_DIV_DEPTH, NamespaceBinding,
    NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, OoxmlText, PartId,
    PrefixTag, REL_TYPE_EXTENDED_PROPERTIES, REL_TYPE_WEB_SETTINGS, StoreRejection, StoryScope,
    TargetMode, WEB_SETTINGS_MANAGED_CHILDREN, WebDivSpec, WebSettingsSpec, WmlBuilder,
    XmlNamespace, add_relationship, ensure_part, find_body, map_store_err, push_unique_part,
    read_app_properties_summary, read_bibliography_from_package, rels_part_for,
    resolve_root_metadata_part, validate_inline_plain_text, validate_non_empty_xml,
    write_bibliography_to_package_with_parts,
};

pub(super) fn apply_upsert_bib_source(
    pkg: &mut OoxmlPackage,
    source: &BibSource,
) -> Result<LifecycleSummary, StoreRejection> {
    source.validate()?;
    let mut store = read_bibliography_from_package(pkg);
    if !store.sources.contains_key(&source.tag) && store.sources.len() >= MAX_BIB_SOURCES {
        return Err(StoreRejection::InvalidArgs(format!(
            "bibliography sources exceed limit of {MAX_BIB_SOURCES}"
        )));
    }
    store.sources.insert(source.tag.clone(), source.clone());
    let touched_parts =
        write_bibliography_to_package_with_parts(pkg, &store).map_err(map_store_err)?;
    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

pub(super) fn apply_delete_bib_source(
    pkg: &mut OoxmlPackage,
    tag: &str,
) -> Result<LifecycleSummary, StoreRejection> {
    validate_non_empty_xml("bibliography tag", tag)?;
    let mut store = read_bibliography_from_package(pkg);
    if store.sources.remove(tag).is_none() {
        return Err(StoreRejection::NodeNotFound);
    }
    let touched_parts =
        write_bibliography_to_package_with_parts(pkg, &store).map_err(map_store_err)?;
    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

pub(super) fn apply_set_citation_style(
    pkg: &mut OoxmlPackage,
    style: CitationStyle,
) -> Result<LifecycleSummary, StoreRejection> {
    let mut store = read_bibliography_from_package(pkg);
    store.selected_style = style;
    let touched_parts =
        write_bibliography_to_package_with_parts(pkg, &store).map_err(map_store_err)?;
    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

pub(super) fn rocx_app_version_string() -> String {
    let ver = env!("CARGO_PKG_VERSION");
    let mut parts = ver.split('.');
    let major = parts
        .next()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);
    let minor = parts
        .next()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(3);
    format!("{major}.{minor:04}")
}

pub(super) fn count_paragraph_breaks_and_sections(
    elem: &OoxmlElement,
    depth: usize,
    acc: &mut DocStatsAccumulator,
) {
    if depth > 64 {
        return;
    }
    if elem.namespace == XmlNamespace::Wml {
        match elem.local_name.as_ref() {
            "del" | "moveFrom" => return,
            "lastRenderedPageBreak" => {
                acc.page_breaks = acc.page_breaks.saturating_add(1);
            }
            "br" => {
                let kind = elem.wml_attr("type").unwrap_or("textWrapping");
                if kind == "page" {
                    acc.page_breaks = acc.page_breaks.saturating_add(1);
                } else {
                    acc.lines = acc.lines.saturating_add(1);
                }
            }
            "sectPr" => {
                let break_type = elem
                    .children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|c| c.is_wml("type"))
                    .and_then(|c| c.wml_attr("val"));
                if !matches!(break_type, Some("continuous")) {
                    acc.page_breaks = acc.page_breaks.saturating_add(1);
                }
            }
            _ => {}
        }
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element() {
            count_paragraph_breaks_and_sections(ce, depth + 1, acc);
        }
    }
}

pub(super) fn collect_body_stats(elem: &OoxmlElement, depth: usize, acc: &mut DocStatsAccumulator) {
    if depth > 128 {
        return;
    }
    if elem.namespace == XmlNamespace::Wml && matches!(elem.local_name.as_ref(), "del" | "moveFrom")
    {
        return;
    }
    if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
        acc.paragraphs = acc.paragraphs.saturating_add(1);
        let text = crate::revision_view::project_final_paragraph_text(elem);
        let words = u32::try_from(text.split_whitespace().count()).unwrap_or(u32::MAX);
        let chars_ws = u32::try_from(text.chars().count()).unwrap_or(u32::MAX);
        let chars_no_ws =
            u32::try_from(text.chars().filter(|c| !c.is_whitespace()).count()).unwrap_or(u32::MAX);
        acc.words = acc.words.saturating_add(words);
        acc.characters_with_spaces = acc.characters_with_spaces.saturating_add(chars_ws);
        acc.characters = acc.characters.saturating_add(chars_no_ws);
        acc.lines = acc.lines.saturating_add((chars_ws / 80).saturating_add(1));
        count_paragraph_breaks_and_sections(elem, 0, acc);
        return;
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element() {
            collect_body_stats(ce, depth + 1, acc);
        }
    }
}

pub(super) fn build_app_prop_elem(
    alloc: &mut NodeIdAllocator,
    local_name: &str,
    value: &str,
) -> Arc<OoxmlElement> {
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::None,
        namespace: XmlNamespace::from_uri(APP_PROPS_NS),
        local_name: Arc::from(local_name),
        meta: None,
        attributes: Box::from([]),
        children: Box::from([OoxmlNode::Text(Arc::new(OoxmlText {
            id: alloc.alloc(),
            value: Box::from(value),
        }))]),
    })
}

pub(super) fn ensure_app_ns_bindings(existing: &[NamespaceBinding]) -> Vec<NamespaceBinding> {
    let mut bindings = existing.to_vec();
    if !bindings
        .iter()
        .any(|b| b.prefix.is_empty() && b.namespace.as_str() == APP_PROPS_NS)
    {
        bindings.push(NamespaceBinding {
            prefix: String::new(),
            namespace: XmlNamespace::from_uri(APP_PROPS_NS),
        });
    }
    bindings
}

pub(super) fn merge_app_properties_children(
    existing_children: &[OoxmlNode],
    updates: &[(&str, String); 8],
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    let mut written = [false; 8];
    let mut next_children = Vec::with_capacity(existing_children.len() + 8);
    for child in existing_children {
        let Some(elem) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        let is_app_ns =
            elem.namespace.as_str() == APP_PROPS_NS || elem.namespace == XmlNamespace::None;
        if is_app_ns
            && let Some(idx) = updates
                .iter()
                .position(|(name, _)| *name == elem.local_name.as_ref())
        {
            if !written[idx] {
                written[idx] = true;
                next_children.push(OoxmlNode::Element(build_app_prop_elem(
                    alloc,
                    updates[idx].0,
                    &updates[idx].1,
                )));
            }
            continue;
        }
        next_children.push(child.clone());
    }
    for (idx, (name, val)) in updates.iter().enumerate() {
        if !written[idx] {
            next_children.push(OoxmlNode::Element(build_app_prop_elem(alloc, name, val)));
        }
    }
    next_children
}

/// Recomputes `docProps/app.xml` document statistics (`Pages`, `Words`, `Characters`,
/// `CharactersWithSpaces`, `Paragraphs`, `Lines`, `Application`, `AppVersion`) from `pkg`.
pub fn recompute_app_properties(
    pkg: &mut OoxmlPackage,
    page_count_override: Option<u32>,
    line_count_override: Option<u32>,
) -> Result<AppPropertiesSummary, StoreRejection> {
    recompute_app_properties_with_parts(pkg, page_count_override, line_count_override, None)
        .map(|(summary, _)| summary)
}

/// Recomputes `docProps/app.xml` document statistics with an optional caller-computed word count.
pub fn recompute_app_properties_with_word_count(
    pkg: &mut OoxmlPackage,
    page_count_override: Option<u32>,
    line_count_override: Option<u32>,
    word_count_override: Option<u32>,
) -> Result<AppPropertiesSummary, StoreRejection> {
    recompute_app_properties_with_parts(
        pkg,
        page_count_override,
        line_count_override,
        word_count_override,
    )
    .map(|(summary, _)| summary)
}

pub(super) fn recompute_app_properties_with_parts(
    pkg: &mut OoxmlPackage,
    page_count_override: Option<u32>,
    line_count_override: Option<u32>,
    word_count_override: Option<u32>,
) -> Result<(AppPropertiesSummary, Vec<PartId>), StoreRejection> {
    let mut acc = DocStatsAccumulator::default();
    if let Ok(body) = find_body(pkg.main_part()) {
        collect_body_stats(body, 0, &mut acc);
    }
    let pages = page_count_override
        .unwrap_or_else(|| acc.page_breaks.saturating_add(1).max(1))
        .max(1);
    let lines = line_count_override.unwrap_or(acc.lines);
    let words = word_count_override.unwrap_or(acc.words);

    let (app_part_id, has_rel) =
        resolve_root_metadata_part(pkg, REL_TYPE_EXTENDED_PROPERTIES, "docProps/app.xml")
            .ok_or_else(|| StoreRejection::InvalidArgs("invalid app properties path".to_owned()))?;
    let existing = pkg.part(&app_part_id).cloned();
    let mut alloc = existing
        .as_ref()
        .map_or_else(NodeIdAllocator::new, NodeIdAllocator::from_part);

    let updates: [(&str, String); 8] = [
        ("Application", "Rocx".to_owned()),
        ("AppVersion", rocx_app_version_string()),
        ("Pages", pages.to_string()),
        ("Words", words.to_string()),
        ("Characters", acc.characters.to_string()),
        (
            "CharactersWithSpaces",
            acc.characters_with_spaces.to_string(),
        ),
        ("Paragraphs", acc.paragraphs.to_string()),
        ("Lines", lines.to_string()),
    ];

    let root_base = if let Some(part) = &existing {
        Arc::clone(&part.root)
    } else {
        Arc::new(OoxmlElement {
            id: alloc.alloc(),
            kind: NodeKind::Generic,
            prefix_tag: PrefixTag::None,
            namespace: XmlNamespace::from_uri(APP_PROPS_NS),
            local_name: Arc::from("Properties"),
            meta: ElementMeta::from_parts(None, Arc::from(ensure_app_ns_bindings(&[]))),
            attributes: Box::new([]),
            children: Box::new([]),
        })
    };
    let next_children = merge_app_properties_children(&root_base.children, &updates, &mut alloc);
    let bindings = ensure_app_ns_bindings(root_base.namespace_bindings());
    let custom_prefix = root_base
        .meta
        .as_ref()
        .and_then(|m| m.custom_prefix.clone());
    let next_root = Arc::new(OoxmlElement {
        id: root_base.id,
        kind: root_base.kind,
        prefix_tag: root_base.prefix_tag,
        namespace: root_base.namespace.clone(),
        local_name: Arc::clone(&root_base.local_name),
        meta: ElementMeta::from_parts(custom_prefix, Arc::from(bindings)),
        attributes: root_base.attributes.clone(),
        children: next_children.into_boxed_slice(),
    });
    ensure_part(
        pkg,
        OoxmlPart {
            part_id: app_part_id.clone(),
            content_type: CONTENT_TYPE_EXTENDED_PROPERTIES.to_owned(),
            root: next_root,
        },
    )
    .map_err(map_store_err)?;

    let mut touched = vec![app_part_id.clone()];
    if !has_rel {
        add_relationship(
            pkg,
            None,
            REL_TYPE_EXTENDED_PROPERTIES,
            app_part_id.as_str(),
            TargetMode::Internal,
        )
        .map_err(map_store_err)?;
        if let Ok(root_rels) = rels_part_for(None) {
            push_unique_part(&mut touched, root_rels);
        }
    }
    Ok((read_app_properties_summary(pkg), touched))
}

pub(super) fn apply_recompute_app_properties_op(
    pkg: &mut OoxmlPackage,
    page_count: Option<u32>,
    line_count: Option<u32>,
) -> Result<LifecycleSummary, StoreRejection> {
    let (_, touched_parts) =
        recompute_app_properties_with_parts(pkg, page_count, line_count, None)?;
    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

pub(super) fn web_settings_part_id(pkg: &OoxmlPackage) -> Option<(PartId, bool)> {
    let main_id = pkg.main_part_id();
    if let Some(rel) = pkg
        .relationships()
        .find_by_type(Some(main_id), REL_TYPE_WEB_SETTINGS)
        && rel.target_mode == TargetMode::Internal
        && let Some(target) = &rel.resolved_target
    {
        return Some((target.clone(), true));
    }
    PartId::new("word/webSettings.xml")
        .ok()
        .map(|fallback| (fallback, false))
}

pub(super) fn wml_on_off_flag(elem: &OoxmlElement) -> bool {
    elem.wml_attr("val")
        .is_none_or(|v| matches!(v.trim(), "1" | "true" | "on"))
}

pub(super) fn parse_web_div(elem: &OoxmlElement, depth: usize) -> Option<WebDivSpec> {
    if depth > MAX_WEB_DIV_DEPTH || !elem.is_wml("div") {
        return None;
    }
    let id = elem.wml_attr("id")?.to_owned();
    let mut spec = WebDivSpec {
        id,
        ..WebDivSpec::default()
    };
    for child in elem.children.iter().filter_map(OoxmlNode::as_element) {
        if child.namespace != XmlNamespace::Wml {
            continue;
        }
        match child.local_name.as_ref() {
            "blockQuote" => spec.block_quote = wml_on_off_flag(child),
            "bodyDiv" => spec.body_div = wml_on_off_flag(child),
            "marLeft" => spec.mar_left_twips = child.wml_attr("val").and_then(|v| v.parse().ok()),
            "marRight" => {
                spec.mar_right_twips = child.wml_attr("val").and_then(|v| v.parse().ok());
            }
            "marTop" => spec.mar_top_twips = child.wml_attr("val").and_then(|v| v.parse().ok()),
            "marBottom" => {
                spec.mar_bottom_twips = child.wml_attr("val").and_then(|v| v.parse().ok());
            }
            "divsChild" => {
                for sub in child.children.iter().filter_map(OoxmlNode::as_element) {
                    if let Some(parsed) = parse_web_div(sub, depth + 1) {
                        spec.children.push(parsed);
                    }
                }
            }
            _ => {}
        }
    }
    Some(spec)
}

/// Reads `word/webSettings.xml` properties if present in `pkg`.
#[must_use]
pub fn read_web_settings(pkg: &OoxmlPackage) -> Option<WebSettingsSpec> {
    let (part_id, _) = web_settings_part_id(pkg)?;
    let part = pkg.part(&part_id)?;
    let mut out = WebSettingsSpec::default();
    for child in part.root.children.iter().filter_map(OoxmlNode::as_element) {
        if child.namespace != XmlNamespace::Wml {
            continue;
        }
        match child.local_name.as_ref() {
            "divs" => {
                for div_el in child.children.iter().filter_map(OoxmlNode::as_element) {
                    if let Some(parsed) = parse_web_div(div_el, 0) {
                        out.divs.push(parsed);
                    }
                }
            }
            "encoding" => out.encoding = child.wml_attr("val").map(str::to_owned),
            "optimizeForBrowser" => out.optimize_for_browser = wml_on_off_flag(child),
            "relyOnVML" => out.rely_on_vml = wml_on_off_flag(child),
            "allowPNG" => out.allow_png = wml_on_off_flag(child),
            "doNotRelyOnCSS" => out.do_not_rely_on_css = wml_on_off_flag(child),
            "doNotSaveAsSingleFile" => out.do_not_save_as_single_file = wml_on_off_flag(child),
            "doNotOrganizeInFolder" => out.do_not_organize_in_folder = wml_on_off_flag(child),
            "doNotUseLongFileNames" => out.do_not_use_long_file_names = wml_on_off_flag(child),
            "pixelsPerInch" => {
                out.pixels_per_inch = child.wml_attr("val").and_then(|v| v.trim().parse().ok());
            }
            "targetScreenSz" => out.target_screen_sz = child.wml_attr("val").map(str::to_owned),
            "saveSmartTagsAsXml" => out.save_smart_tags_as_xml = wml_on_off_flag(child),
            _ => {}
        }
    }
    Some(out)
}

pub(super) fn validate_web_divs(
    divs: &[WebDivSpec],
    depth: usize,
    total_count: &mut usize,
) -> Result<(), StoreRejection> {
    if depth > MAX_WEB_DIV_DEPTH {
        return Err(StoreRejection::InvalidArgs(format!(
            "webSettings div nesting exceeds {MAX_WEB_DIV_DEPTH}"
        )));
    }
    for div in divs {
        *total_count += 1;
        if *total_count > MAX_WEB_DIV_COUNT {
            return Err(StoreRejection::InvalidArgs(format!(
                "webSettings div count exceeds {MAX_WEB_DIV_COUNT}"
            )));
        }
        validate_non_empty_xml("webSettings div id", &div.id)?;
        validate_inline_plain_text("webSettings div id", &div.id)?;
        for (label, val) in [
            ("marLeft", div.mar_left_twips),
            ("marRight", div.mar_right_twips),
            ("marTop", div.mar_top_twips),
            ("marBottom", div.mar_bottom_twips),
        ] {
            if let Some(m) = val
                && !(0..=MAX_TWIPS_SIGNED).contains(&m)
            {
                return Err(StoreRejection::InvalidArgs(format!(
                    "webSettings div {label} ({m}) out of range 0..={MAX_TWIPS_SIGNED}"
                )));
            }
        }
        validate_web_divs(&div.children, depth + 1, total_count)?;
    }
    Ok(())
}

pub(super) fn build_web_div_elem(
    div: &WebDivSpec,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut ch = Vec::new();
    if div.block_quote {
        ch.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "blockQuote",
            Vec::new(),
            Vec::new(),
        )));
    }
    if div.body_div {
        ch.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "bodyDiv",
            Vec::new(),
            Vec::new(),
        )));
    }
    for (local, val) in [
        ("marLeft", div.mar_left_twips),
        ("marRight", div.mar_right_twips),
        ("marTop", div.mar_top_twips),
        ("marBottom", div.mar_bottom_twips),
    ] {
        if let Some(v) = val {
            ch.push(OoxmlNode::Element(builder.generic_wml(
                alloc.alloc(),
                local,
                vec![builder.attr("val", v.to_string())],
                Vec::new(),
            )));
        }
    }
    if !div.children.is_empty() {
        let sub_divs: Vec<OoxmlNode> = div
            .children
            .iter()
            .map(|c| OoxmlNode::Element(build_web_div_elem(c, builder, alloc)))
            .collect();
        ch.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "divsChild",
            Vec::new(),
            sub_divs,
        )));
    }
    builder.generic_wml(
        alloc.alloc(),
        "div",
        vec![builder.attr("id", div.id.as_str())],
        ch,
    )
}

pub(super) fn build_web_settings_children(
    existing: &[OoxmlNode],
    spec: &WebSettingsSpec,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    let mut next: Vec<OoxmlNode> = Vec::new();
    if !spec.divs.is_empty() {
        let div_nodes = spec
            .divs
            .iter()
            .map(|d| OoxmlNode::Element(build_web_div_elem(d, builder, alloc)))
            .collect();
        next.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "divs",
            Vec::new(),
            div_nodes,
        )));
    }
    if let Some(enc) = spec.encoding.as_deref() {
        next.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "encoding",
            vec![builder.attr("val", enc)],
            Vec::new(),
        )));
    }
    for (local, enabled) in [
        ("optimizeForBrowser", spec.optimize_for_browser),
        ("relyOnVML", spec.rely_on_vml),
        ("allowPNG", spec.allow_png),
        ("doNotRelyOnCSS", spec.do_not_rely_on_css),
        ("doNotSaveAsSingleFile", spec.do_not_save_as_single_file),
        ("doNotOrganizeInFolder", spec.do_not_organize_in_folder),
        ("doNotUseLongFileNames", spec.do_not_use_long_file_names),
    ] {
        if enabled {
            next.push(OoxmlNode::Element(builder.generic_wml(
                alloc.alloc(),
                local,
                Vec::new(),
                Vec::new(),
            )));
        }
    }
    if let Some(ppi) = spec.pixels_per_inch {
        next.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "pixelsPerInch",
            vec![builder.attr("val", ppi.to_string())],
            Vec::new(),
        )));
    }
    if let Some(sz) = spec.target_screen_sz.as_deref() {
        next.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "targetScreenSz",
            vec![builder.attr("val", sz)],
            Vec::new(),
        )));
    }
    if spec.save_smart_tags_as_xml {
        next.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "saveSmartTagsAsXml",
            Vec::new(),
            Vec::new(),
        )));
    }
    for node in existing {
        if node.as_element().is_none_or(|e| {
            e.namespace != XmlNamespace::Wml
                || !WEB_SETTINGS_MANAGED_CHILDREN.contains(&e.local_name.as_ref())
        }) {
            next.push(node.clone());
        }
    }
    next
}

pub(super) fn write_web_settings_with_parts(
    pkg: &mut OoxmlPackage,
    spec: &WebSettingsSpec,
) -> Result<(PartId, Vec<PartId>), StoreRejection> {
    let mut div_count = 0usize;
    validate_web_divs(&spec.divs, 0, &mut div_count)?;
    if let Some(enc) = spec.encoding.as_deref() {
        validate_non_empty_xml("webSettings encoding", enc)?;
        validate_inline_plain_text("webSettings encoding", enc)?;
    }
    if let Some(sz) = spec.target_screen_sz.as_deref() {
        validate_non_empty_xml("webSettings targetScreenSz", sz)?;
        validate_inline_plain_text("webSettings targetScreenSz", sz)?;
    }

    let (part_id, has_rel) = web_settings_part_id(pkg)
        .ok_or_else(|| StoreRejection::InvalidArgs("invalid webSettings part path".to_owned()))?;
    let existing = pkg.part(&part_id).cloned();
    let mut alloc = existing
        .as_ref()
        .map_or_else(NodeIdAllocator::new, NodeIdAllocator::from_part);

    let root_base = if let Some(part) = &existing {
        Arc::clone(&part.root)
    } else {
        Arc::new(OoxmlElement {
            id: alloc.alloc(),
            kind: NodeKind::Generic,
            prefix_tag: PrefixTag::W,
            namespace: XmlNamespace::Wml,
            local_name: Arc::from("webSettings"),
            meta: ElementMeta::from_parts(
                None,
                Arc::from([NamespaceBinding {
                    prefix: "w".to_owned(),
                    namespace: XmlNamespace::Wml,
                }]),
            ),
            attributes: Box::new([]),
            children: Box::new([]),
        })
    };
    let builder = WmlBuilder::for_bindings(root_base.namespace_bindings());
    let next_children =
        build_web_settings_children(&root_base.children, spec, &builder, &mut alloc);

    ensure_part(
        pkg,
        OoxmlPart {
            part_id: part_id.clone(),
            content_type: CONTENT_TYPE_WEB_SETTINGS.to_owned(),
            root: root_base.with_children(next_children),
        },
    )
    .map_err(map_store_err)?;

    let mut touched = vec![part_id.clone()];
    if !has_rel {
        let main_id = pkg.main_part_id().clone();
        let rel_target = part_id
            .as_str()
            .strip_prefix("word/")
            .unwrap_or(part_id.as_str())
            .to_owned();
        add_relationship(
            pkg,
            Some(&main_id),
            REL_TYPE_WEB_SETTINGS,
            &rel_target,
            TargetMode::Internal,
        )
        .map_err(map_store_err)?;
        if let Ok(main_rels) = rels_part_for(Some(&main_id)) {
            push_unique_part(&mut touched, main_rels);
        }
    }
    Ok((part_id, touched))
}

/// Creates or updates `word/webSettings.xml`, wiring `[Content_Types].xml` and `word/_rels/document.xml.rels`.
pub fn write_web_settings(
    pkg: &mut OoxmlPackage,
    spec: &WebSettingsSpec,
) -> Result<PartId, StoreRejection> {
    write_web_settings_with_parts(pkg, spec).map(|(part_id, _)| part_id)
}

pub(super) fn apply_set_web_settings_op(
    pkg: &mut OoxmlPackage,
    spec: &WebSettingsSpec,
) -> Result<LifecycleSummary, StoreRejection> {
    let (_, touched_parts) = write_web_settings_with_parts(pkg, spec)?;
    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}
