use super::{
    ALLOWED_NUM_FORMATS, Arc, BTreeMap, BTreeSet, HyphenationAcrossPageRule, HyphenationSettings,
    LifecycleSummary, MAX_LIST_ORDINAL, MAX_LVL_TEXT_CHARS, MAX_TWIPS_SIGNED, MailMergeSettings,
    MultilevelListLevelSpec, MultilevelListSpec, NodeId, NodeIdAllocator, NodeKind, OoxmlElement,
    OoxmlNode, OoxmlPackage, OoxmlPart, PartId, PartIndex, REL_TYPE_NUMBERING, ROCX_EXT_NS,
    ROCX_HYPH_ACROSS_PAGE, ROCX_HYPH_COMPAT_LEGACY_URI, ROCX_HYPH_MIN_LEADING,
    ROCX_HYPH_MIN_TRAILING, ROCX_HYPH_MIN_WORD_LEN, ROCX_WS_DESIRED_PCT, ROCX_WS_ENABLED,
    ROCX_WS_MAX_PCT, ROCX_WS_MIN_PCT, StoreRejection, StoryScope, TargetMode, WmlBuilder,
    WordSpacingControl, XmlNamespace, ancestor_sdt_lock, build_num_pr, ensure_part,
    find_element_indexed, find_ppr, is_valid_xml_text, map_store_err, push_settings_outcome_parts,
    push_unique_part, subtree_has_revision_markup, update_paragraph_with_ppr_children,
    update_settings_element_with, upsert_settings_element, validate_mail_merge_settings,
    validate_ncname, validate_non_empty_xml, wml_flag_element, wml_val_element,
    write_mail_merge_settings,
};

pub(super) fn is_rocx_hyphenation_compat_setting(node: &OoxmlNode) -> bool {
    node.as_element().is_some_and(|e| {
        e.is_wml("compatSetting")
            && matches!(
                e.wml_attr("uri"),
                Some(ROCX_EXT_NS) | Some(ROCX_HYPH_COMPAT_LEGACY_URI)
            )
            && e.wml_attr("name").is_some_and(|n| {
                matches!(
                    n,
                    ROCX_HYPH_MIN_WORD_LEN
                        | ROCX_HYPH_MIN_LEADING
                        | ROCX_HYPH_MIN_TRAILING
                        | ROCX_HYPH_ACROSS_PAGE
                        | ROCX_WS_ENABLED
                        | ROCX_WS_MIN_PCT
                        | ROCX_WS_DESIRED_PCT
                        | ROCX_WS_MAX_PCT
                )
            })
    })
}

pub(super) fn apply_compat_hyphenation_setting(
    settings: &mut HyphenationSettings,
    name: &str,
    val: &str,
) {
    let trimmed = val.trim();
    match name {
        ROCX_HYPH_MIN_WORD_LEN => {
            if let Ok(v) = trimmed.parse::<u8>() {
                settings.min_word_length = v.clamp(
                    HyphenationSettings::MIN_WORD_LENGTH,
                    HyphenationSettings::MAX_WORD_LENGTH,
                );
            }
        }
        ROCX_HYPH_MIN_LEADING => {
            if let Ok(v) = trimmed.parse::<u8>() {
                settings.min_leading_chars = v.clamp(
                    HyphenationSettings::MIN_EDGE_CHARS,
                    HyphenationSettings::MAX_EDGE_CHARS,
                );
            }
        }
        ROCX_HYPH_MIN_TRAILING => {
            if let Ok(v) = trimmed.parse::<u8>() {
                settings.min_trailing_chars = v.clamp(
                    HyphenationSettings::MIN_EDGE_CHARS,
                    HyphenationSettings::MAX_EDGE_CHARS,
                );
            }
        }
        ROCX_HYPH_ACROSS_PAGE => {
            if let Some(rule) = HyphenationAcrossPageRule::from_id_str(trimmed) {
                settings.across_page_rule = rule;
            }
        }
        ROCX_WS_ENABLED => {
            settings.word_spacing.enabled =
                crate::styles::model::wml_on_off_attr(Some(trimmed), true);
        }
        ROCX_WS_MIN_PCT => {
            if let Ok(v) = trimmed.parse::<u16>() {
                settings.word_spacing.min_pct = v.clamp(
                    WordSpacingControl::MIN_PCT_LOWER,
                    WordSpacingControl::MIN_PCT_UPPER,
                );
            }
        }
        ROCX_WS_DESIRED_PCT => {
            if let Ok(v) = trimmed.parse::<u16>() {
                settings.word_spacing.desired_pct = v.clamp(
                    WordSpacingControl::MIN_PCT_LOWER,
                    WordSpacingControl::DESIRED_PCT_UPPER,
                );
            }
        }
        ROCX_WS_MAX_PCT => {
            if let Ok(v) = trimmed.parse::<u16>() {
                settings.word_spacing.max_pct = v.clamp(
                    WordSpacingControl::MAX_PCT_LOWER,
                    WordSpacingControl::MAX_PCT_UPPER,
                );
            }
        }
        _ => {}
    }
}

pub(super) fn sanitize_read_hyphenation_settings(settings: &mut HyphenationSettings) {
    let min_combined =
        u16::from(settings.min_leading_chars) + u16::from(settings.min_trailing_chars);
    if min_combined > u16::from(settings.min_word_length) {
        if min_combined <= u16::from(HyphenationSettings::MAX_WORD_LENGTH) {
            settings.min_word_length = min_combined as u8;
        } else {
            settings.min_word_length = HyphenationSettings::DEFAULT_MIN_WORD_LENGTH;
            settings.min_leading_chars = HyphenationSettings::DEFAULT_EDGE_CHARS;
            settings.min_trailing_chars = HyphenationSettings::DEFAULT_EDGE_CHARS;
        }
    }
    if settings.word_spacing.desired_pct < settings.word_spacing.min_pct {
        settings.word_spacing.desired_pct = settings.word_spacing.min_pct;
    }
    if settings.word_spacing.max_pct < settings.word_spacing.desired_pct {
        settings.word_spacing.max_pct = settings
            .word_spacing
            .desired_pct
            .max(WordSpacingControl::MAX_PCT_LOWER);
    }
}

pub(super) fn apply_settings_child_hyphenation(
    settings: &mut HyphenationSettings,
    elem: &OoxmlElement,
) {
    if elem.namespace != XmlNamespace::Wml {
        return;
    }
    match elem.local_name.as_ref() {
        "autoHyphenation" => {
            settings.auto_hyphenation =
                crate::styles::model::wml_on_off_attr(elem.wml_attr("val"), true);
        }
        "doNotHyphenateCaps" => {
            settings.hyphenate_caps =
                !crate::styles::model::wml_on_off_attr(elem.wml_attr("val"), true);
        }
        "hyphenationZone" => {
            if let Some(tw) = elem
                .wml_attr("val")
                .and_then(|v| v.trim().parse::<u32>().ok())
            {
                settings.hyphenation_zone_twips = tw.min(HyphenationSettings::MAX_ZONE_TWIPS);
            }
        }
        "consecutiveHyphenLimit" => {
            if let Some(n) = elem
                .wml_attr("val")
                .and_then(|v| v.trim().parse::<u16>().ok())
            {
                settings.consecutive_hyphen_limit =
                    n.min(HyphenationSettings::MAX_CONSECUTIVE_LIMIT);
            }
        }
        "compat" => {
            for child in &elem.children {
                if is_rocx_hyphenation_compat_setting(child)
                    && let Some(ce) = child.as_element()
                    && let (Some(name), Some(val)) = (ce.wml_attr("name"), ce.wml_attr("val"))
                {
                    apply_compat_hyphenation_setting(settings, name, val);
                }
            }
        }
        _ => {}
    }
}

/// Reads document-level automatic hyphenation and word-spacing settings from `word/settings.xml`.
#[must_use]
pub fn read_hyphenation_settings(pkg: &OoxmlPackage) -> HyphenationSettings {
    let mut settings = HyphenationSettings::default();
    let Some(settings_id) = crate::package_edit::settings_part_id(pkg) else {
        return settings;
    };
    let Some(part) = pkg.part(&settings_id) else {
        return settings;
    };
    for node in &part.root.children {
        if let Some(elem) = node.as_element() {
            apply_settings_child_hyphenation(&mut settings, elem);
        }
    }
    sanitize_read_hyphenation_settings(&mut settings);
    settings
}

pub(super) fn collect_non_default_hyphenation_compat(
    settings: HyphenationSettings,
) -> Vec<(&'static str, String)> {
    let defaults = HyphenationSettings::default();
    let mut entries = Vec::new();
    if settings.min_word_length != defaults.min_word_length {
        entries.push((ROCX_HYPH_MIN_WORD_LEN, settings.min_word_length.to_string()));
    }
    if settings.min_leading_chars != defaults.min_leading_chars {
        entries.push((
            ROCX_HYPH_MIN_LEADING,
            settings.min_leading_chars.to_string(),
        ));
    }
    if settings.min_trailing_chars != defaults.min_trailing_chars {
        entries.push((
            ROCX_HYPH_MIN_TRAILING,
            settings.min_trailing_chars.to_string(),
        ));
    }
    if settings.across_page_rule != defaults.across_page_rule {
        entries.push((
            ROCX_HYPH_ACROSS_PAGE,
            settings.across_page_rule.as_id_str().to_owned(),
        ));
    }
    if settings.word_spacing.enabled {
        entries.push((ROCX_WS_ENABLED, "1".to_owned()));
    }
    if settings.word_spacing.min_pct != defaults.word_spacing.min_pct {
        entries.push((ROCX_WS_MIN_PCT, settings.word_spacing.min_pct.to_string()));
    }
    if settings.word_spacing.desired_pct != defaults.word_spacing.desired_pct {
        entries.push((
            ROCX_WS_DESIRED_PCT,
            settings.word_spacing.desired_pct.to_string(),
        ));
    }
    if settings.word_spacing.max_pct != defaults.word_spacing.max_pct {
        entries.push((ROCX_WS_MAX_PCT, settings.word_spacing.max_pct.to_string()));
    }
    entries
}

pub(super) fn apply_set_hyphenation_settings(
    pkg: &mut OoxmlPackage,
    settings: HyphenationSettings,
) -> Result<LifecycleSummary, StoreRejection> {
    settings
        .validate()
        .map_err(|err| StoreRejection::InvalidArgs(err.to_string()))?;

    let mut touched = Vec::new();
    let auto_elem = settings
        .auto_hyphenation
        .then(|| wml_flag_element("autoHyphenation"));
    push_settings_outcome_parts(
        &mut touched,
        upsert_settings_element(pkg, "autoHyphenation", auto_elem).map_err(map_store_err)?,
    );

    let limit_elem = (settings.consecutive_hyphen_limit > 0).then(|| {
        wml_val_element(
            "consecutiveHyphenLimit",
            settings.consecutive_hyphen_limit.to_string(),
        )
    });
    push_settings_outcome_parts(
        &mut touched,
        upsert_settings_element(pkg, "consecutiveHyphenLimit", limit_elem)
            .map_err(map_store_err)?,
    );

    let zone_elem = (settings.auto_hyphenation
        || settings.hyphenation_zone_twips != HyphenationSettings::DEFAULT_ZONE_TWIPS)
        .then(|| {
            wml_val_element(
                "hyphenationZone",
                settings.hyphenation_zone_twips.to_string(),
            )
        });
    push_settings_outcome_parts(
        &mut touched,
        upsert_settings_element(pkg, "hyphenationZone", zone_elem).map_err(map_store_err)?,
    );

    let caps_elem = (!settings.hyphenate_caps).then(|| wml_flag_element("doNotHyphenateCaps"));
    push_settings_outcome_parts(
        &mut touched,
        upsert_settings_element(pkg, "doNotHyphenateCaps", caps_elem).map_err(map_store_err)?,
    );

    let compat_entries = collect_non_default_hyphenation_compat(settings);
    let has_existing_hyph_compat = crate::package_edit::settings_part_id(pkg)
        .and_then(|id| pkg.part(&id))
        .is_some_and(|part| {
            part.root
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|e| e.is_wml("compat"))
                .flat_map(|c| c.children.iter())
                .any(is_rocx_hyphenation_compat_setting)
        });
    if has_existing_hyph_compat || !compat_entries.is_empty() {
        let outcome = update_settings_element_with(pkg, "compat", |builder, alloc, existing| {
            let mut children: Vec<OoxmlNode> = existing
                .map(|e| {
                    e.children
                        .iter()
                        .filter(|n| !is_rocx_hyphenation_compat_setting(n))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            for (name, val) in &compat_entries {
                let setting = builder.generic_wml(
                    alloc.alloc(),
                    "compatSetting",
                    vec![
                        builder.attr("name", *name),
                        builder.attr("uri", ROCX_EXT_NS),
                        builder.attr("val", val.as_str()),
                    ],
                    Vec::new(),
                );
                children.push(OoxmlNode::Element(setting));
            }
            if children.is_empty() {
                return None;
            }
            let id = existing.map_or_else(|| alloc.alloc(), |e| e.id);
            Some(builder.generic_wml(id, "compat", Vec::new(), children))
        })
        .map_err(map_store_err)?;
        push_settings_outcome_parts(&mut touched, outcome);
    }

    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: touched,
    })
}

pub(super) fn apply_set_mail_merge_settings(
    pkg: &mut OoxmlPackage,
    settings: Option<&MailMergeSettings>,
) -> Result<LifecycleSummary, StoreRejection> {
    if let Some(s) = settings {
        validate_mail_merge_settings(s)
            .map_err(|err| StoreRejection::InvalidArgs(err.to_string()))?;
    }
    let outcome = write_mail_merge_settings(pkg, settings).map_err(map_store_err)?;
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

pub(super) fn validate_level_spec(
    lvl: &MultilevelListLevelSpec,
    seen_ilvls: &mut BTreeSet<u8>,
    seen_styles: &mut BTreeSet<String>,
) -> Result<(), StoreRejection> {
    if lvl.ilvl > 8 {
        return Err(StoreRejection::InvalidArgs(format!(
            "multilevel list level {} must be 0..=8",
            lvl.ilvl
        )));
    }
    if !seen_ilvls.insert(lvl.ilvl) {
        return Err(StoreRejection::InvalidArgs(format!(
            "duplicate ilvl {} in multilevel list",
            lvl.ilvl
        )));
    }
    if lvl.start > MAX_LIST_ORDINAL {
        return Err(StoreRejection::InvalidArgs(format!(
            "list start {} exceeds maximum {MAX_LIST_ORDINAL}",
            lvl.start
        )));
    }
    if !ALLOWED_NUM_FORMATS.contains(&lvl.num_fmt.as_str()) {
        return Err(StoreRejection::InvalidArgs(format!(
            "unsupported numFmt `{}`",
            lvl.num_fmt
        )));
    }
    if let Some(ref custom_fmt) = lvl.custom_format {
        if lvl.num_fmt != "custom" {
            return Err(StoreRejection::InvalidArgs(
                "custom_format is only valid when numFmt is `custom`".to_owned(),
            ));
        }
        validate_non_empty_xml("custom_format", custom_fmt)?;
        if custom_fmt.chars().count() > MAX_LVL_TEXT_CHARS {
            return Err(StoreRejection::InvalidArgs(format!(
                "custom_format exceeds {MAX_LVL_TEXT_CHARS} characters"
            )));
        }
    }
    if !is_valid_xml_text(&lvl.lvl_text) || lvl.lvl_text.chars().count() > MAX_LVL_TEXT_CHARS {
        return Err(StoreRejection::InvalidArgs(format!(
            "lvlText must be valid XML text with at most {MAX_LVL_TEXT_CHARS} characters"
        )));
    }
    if !matches!(lvl.lvl_jc.as_str(), "left" | "center" | "right") {
        return Err(StoreRejection::InvalidArgs(format!(
            "unsupported lvlJc `{}`",
            lvl.lvl_jc
        )));
    }
    if !matches!(lvl.suff.as_str(), "tab" | "space" | "nothing") {
        return Err(StoreRejection::InvalidArgs(format!(
            "unsupported suff `{}`",
            lvl.suff
        )));
    }
    if lvl.lvl_restart.is_some_and(|r| r > 9) {
        return Err(StoreRejection::InvalidArgs(
            "lvlRestart must be 0..=9".to_owned(),
        ));
    }
    if let Some(ref sid) = lvl.linked_style_id {
        validate_non_empty_xml("linked_style_id", sid)?;
        if sid.chars().count() > 128 {
            return Err(StoreRejection::InvalidArgs(
                "linked_style_id exceeds 128 characters".to_owned(),
            ));
        }
        if !seen_styles.insert(sid.clone()) {
            return Err(StoreRejection::InvalidArgs(format!(
                "duplicate linked_style_id `{sid}` in multilevel list"
            )));
        }
    }
    if lvl.indent_left_twips < 0
        || lvl.indent_left_twips > MAX_TWIPS_SIGNED
        || lvl.hanging_twips < 0
        || lvl.hanging_twips > MAX_TWIPS_SIGNED
    {
        return Err(StoreRejection::InvalidArgs(
            "level indents must be non-negative and within valid twips bounds".to_owned(),
        ));
    }
    Ok(())
}

pub(super) fn validate_multilevel_list_spec(
    spec: &MultilevelListSpec,
    initial_level: u8,
) -> Result<(), StoreRejection> {
    if initial_level > 8 {
        return Err(StoreRejection::InvalidArgs(format!(
            "initial_level {initial_level} must be 0..=8"
        )));
    }
    if spec.levels.is_empty() || spec.levels.len() > 9 {
        return Err(StoreRejection::InvalidArgs(
            "multilevel list must specify 1..=9 levels".to_owned(),
        ));
    }
    if let Some(ref name) = spec.name {
        validate_non_empty_xml("name", name)?;
        if name.chars().count() > 128 {
            return Err(StoreRejection::InvalidArgs(
                "list name exceeds 128 characters".to_owned(),
            ));
        }
    }
    if let Some(ref sid) = spec.style_id {
        validate_ncname("style_id", sid)?;
        if sid.chars().count() > 128 {
            return Err(StoreRejection::InvalidArgs(
                "style_id exceeds 128 characters".to_owned(),
            ));
        }
    }
    let mut seen_ilvls = BTreeSet::new();
    let mut seen_styles = BTreeSet::new();
    for lvl in &spec.levels {
        validate_level_spec(lvl, &mut seen_ilvls, &mut seen_styles)?;
    }
    Ok(())
}

pub(super) fn find_numbering_part_ref(pkg: &OoxmlPackage) -> Option<&OoxmlPart> {
    let main_id = pkg.main_part_id();
    for rel in pkg.relationships().for_owner(Some(main_id)) {
        if rel.rel_type == REL_TYPE_NUMBERING
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && let Some(part) = pkg.part(target)
        {
            return Some(part);
        }
    }
    let fallback = PartId::new("word/numbering.xml").ok()?;
    pkg.part(&fallback)
}

pub(crate) fn next_unused_wml_id(
    part: &OoxmlPart,
    elem_local: &str,
    attr_local: &str,
    min_id: u32,
) -> u32 {
    let used: BTreeSet<u32> = part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml(elem_local))
        .filter_map(|e| e.wml_attr(attr_local))
        .filter_map(|v| v.parse::<u32>().ok())
        .collect();
    (min_id..).find(|id| !used.contains(id)).unwrap_or(min_id)
}

pub(super) fn build_multilevel_lvl_element(
    spec: &MultilevelListLevelSpec,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut children = Vec::with_capacity(10);
    children.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "start",
        vec![builder.attr("val", spec.start.to_string())],
        Vec::new(),
    )));
    let mut num_fmt_attrs = vec![builder.attr("val", spec.num_fmt.as_str())];
    if spec.num_fmt == "custom"
        && let Some(ref custom_fmt) = spec.custom_format
    {
        num_fmt_attrs.push(builder.attr("format", custom_fmt.as_str()));
    }
    children.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "numFmt",
        num_fmt_attrs,
        Vec::new(),
    )));
    if let Some(restart) = spec.lvl_restart {
        children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "lvlRestart",
            vec![builder.attr("val", restart.to_string())],
            Vec::new(),
        )));
    }
    if let Some(ref style_id) = spec.linked_style_id {
        children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "pStyle",
            vec![builder.attr("val", style_id.as_str())],
            Vec::new(),
        )));
    }
    if spec.is_lgl {
        children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "isLgl",
            Vec::new(),
            Vec::new(),
        )));
    }
    children.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "suff",
        vec![builder.attr("val", spec.suff.as_str())],
        Vec::new(),
    )));
    children.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "lvlText",
        vec![builder.attr("val", spec.lvl_text.as_str())],
        Vec::new(),
    )));
    children.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "lvlJc",
        vec![builder.attr("val", spec.lvl_jc.as_str())],
        Vec::new(),
    )));
    let ind = builder.generic_wml(
        alloc.alloc(),
        "ind",
        vec![
            builder.attr("left", spec.indent_left_twips.to_string()),
            builder.attr("hanging", spec.hanging_twips.to_string()),
        ],
        Vec::new(),
    );
    children.push(OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::ParagraphProperties,
        "pPr",
        Vec::new(),
        vec![OoxmlNode::Element(ind)],
    )));
    if spec.num_fmt == "bullet" {
        let rfonts = builder.generic_wml(
            alloc.alloc(),
            "rFonts",
            vec![
                builder.attr("ascii", "Symbol"),
                builder.attr("hAnsi", "Symbol"),
                builder.attr("hint", "default"),
            ],
            Vec::new(),
        );
        children.push(OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            NodeKind::RunProperties,
            "rPr",
            Vec::new(),
            vec![OoxmlNode::Element(rfonts)],
        )));
    }
    builder.generic_wml(
        alloc.alloc(),
        "lvl",
        vec![builder.attr("ilvl", spec.ilvl.to_string())],
        children,
    )
}

pub(super) fn strip_stale_abstract_style_link(
    root: &Arc<OoxmlElement>,
    style_id: &str,
) -> Arc<OoxmlElement> {
    let mut root_changed = false;
    let mut next_root_children = Vec::with_capacity(root.children.len());
    for node in &root.children {
        if let Some(elem) = node.as_element()
            && elem.is_wml("abstractNum")
        {
            let has_stale = elem
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|c| c.is_wml("styleLink") && c.wml_attr("val") == Some(style_id));
            if has_stale {
                let filtered: Vec<OoxmlNode> = elem
                    .children
                    .iter()
                    .filter(|n| {
                        n.as_element().is_none_or(|c| {
                            !(c.is_wml("styleLink") && c.wml_attr("val") == Some(style_id))
                        })
                    })
                    .cloned()
                    .collect();
                next_root_children.push(OoxmlNode::Element(elem.with_children(filtered)));
                root_changed = true;
                continue;
            }
        }
        next_root_children.push(node.clone());
    }
    if root_changed {
        root.with_children(next_root_children)
    } else {
        Arc::clone(root)
    }
}

pub(crate) fn insert_abstract_and_num_in_order(
    root: &Arc<OoxmlElement>,
    abstract_num: Option<Arc<OoxmlElement>>,
    num_elem: Arc<OoxmlElement>,
) -> Arc<OoxmlElement> {
    let mut next_children = Vec::with_capacity(root.children.len() + 2);
    let mut inserted_abs = abstract_num.is_none();
    let mut inserted_num = false;
    for child in &root.children {
        let is_num = child.as_element().is_some_and(|e| e.is_wml("num"));
        let is_cleanup = child
            .as_element()
            .is_some_and(|e| e.is_wml("numIdMacAtCleanup"));
        if (is_num || is_cleanup) && !inserted_abs {
            if let Some(ref abs) = abstract_num {
                next_children.push(OoxmlNode::Element(Arc::clone(abs)));
            }
            inserted_abs = true;
        }
        if is_cleanup && !inserted_num {
            next_children.push(OoxmlNode::Element(Arc::clone(&num_elem)));
            inserted_num = true;
        }
        next_children.push(child.clone());
    }
    if !inserted_abs && let Some(abs) = abstract_num {
        next_children.push(OoxmlNode::Element(abs));
    }
    if !inserted_num {
        next_children.push(OoxmlNode::Element(num_elem));
    }
    root.with_children(next_children)
}

pub(super) fn rewrite_paragraphs_num_pr(
    elem: &Arc<OoxmlElement>,
    updates: &BTreeMap<NodeId, (String, u8)>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    if elem.is_wml("p")
        && let Some((num_id, ilvl)) = updates.get(&elem.id)
    {
        let ppr_children = find_ppr(elem).map_or(&[][..], |(_, p)| &p.children);
        let mut next_ppr: Vec<OoxmlNode> = ppr_children
            .iter()
            .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("numPr")))
            .cloned()
            .collect();
        next_ppr.push(OoxmlNode::Element(build_num_pr(
            *ilvl, num_id, builder, alloc,
        )));
        return update_paragraph_with_ppr_children(elem, next_ppr, builder, alloc);
    }
    let mut changed = false;
    let mut next_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            let rewritten = rewrite_paragraphs_num_pr(ce, updates, builder, alloc);
            if !Arc::ptr_eq(&rewritten, ce) {
                changed = true;
            }
            next_children.push(OoxmlNode::Element(rewritten));
        } else {
            next_children.push(child.clone());
        }
    }
    if changed {
        elem.with_children(next_children)
    } else {
        Arc::clone(elem)
    }
}

pub(super) fn apply_num_pr_updates_to_main(
    pkg: &mut OoxmlPackage,
    updates: &BTreeMap<NodeId, (String, u8)>,
    dirty_nodes: &mut Vec<NodeId>,
    touched: &mut Vec<PartId>,
) -> Result<(), StoreRejection> {
    if updates.is_empty() {
        return Ok(());
    }
    let main_id = pkg.main_part_id().clone();
    let main_part = pkg.main_part().clone();
    let main_index = PartIndex::build(&main_part);
    for &pid in updates.keys() {
        let para = find_element_indexed(&main_part, &main_index, pid)
            .filter(|e| e.is_wml("p"))
            .ok_or(StoreRejection::NodeNotFound)?;
        if subtree_has_revision_markup(para) {
            return Err(StoreRejection::TrackedChangesUnsupported);
        }
        if ancestor_sdt_lock(&main_part, &main_index, pid).content_locked {
            return Err(StoreRejection::ContentControlLocked);
        }
    }
    let mut alloc = NodeIdAllocator::from_part(&main_part);
    let builder = WmlBuilder::for_part(&main_part);
    let next_root = rewrite_paragraphs_num_pr(&main_part.root, updates, &builder, &mut alloc);
    let next_part = OoxmlPart {
        part_id: main_part.part_id.clone(),
        content_type: main_part.content_type.clone(),
        root: next_root,
    };
    ensure_part(pkg, next_part).map_err(map_store_err)?;
    push_unique_part(touched, main_id);
    dirty_nodes.extend(updates.keys().copied());
    Ok(())
}
