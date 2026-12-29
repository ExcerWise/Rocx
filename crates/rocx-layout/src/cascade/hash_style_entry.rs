use super::{
    Arc, BTreeMap, BTreeSet, BorderEdgeWrite, CjkLocale, CombineBrackets, DEFAULT_TAB_STOP_TWIPS,
    Digest, DocDefaults, EastAsianLayoutSpec, FitTextSpec, FontVariationCoord, KinsokuSettings,
    LanguageTag, LineSpacing, LineSpacingRule, MAX_KINSOKU_CHARS_LEN, MAX_KINSOKU_SETTINGS_ENTRIES,
    MAX_PARAGRAPH_SPACING_PT, MarkupViewMode, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlProperty,
    OpenTypeFeatureSettings, PartialMarginsPt, Sha256, Sha256EffectSink, StyleEntry, StyleKind,
    TabEdit, TableBorderWrite, TableStyleRegion, TextEffectsSpec, ThemeCatalog, Twips,
    XmlNamespace, list_styles, parse_doc_defaults, read_core_language, styles_part_id,
};

pub(super) fn toggle_index(local_name: &str) -> Option<usize> {
    match local_name {
        "b" => Some(0),
        "bCs" => Some(1),
        "caps" => Some(2),
        "emboss" => Some(3),
        "i" => Some(4),
        "iCs" => Some(5),
        "imprint" => Some(6),
        "outline" => Some(7),
        "shadow" => Some(8),
        "smallCaps" => Some(9),
        "strike" => Some(10),
        "vanish" => Some(11),
        _ => None,
    }
}

pub(super) fn on_off_prop(prop: &OoxmlProperty) -> bool {
    prop.attributes.get("val").is_none_or(|raw| on_off_str(raw))
}

pub(crate) fn on_off_str(raw: &str) -> bool {
    !matches!(raw, "0" | "false" | "off")
}

pub(super) fn set_flag(flags: &mut u16, bit: u16, enabled: bool) {
    if enabled {
        *flags |= bit;
    } else {
        *flags &= !bit;
    }
}

pub(super) fn set_flag_u32(flags: &mut u32, bit: u32, enabled: bool) {
    if enabled {
        *flags |= bit;
    } else {
        *flags &= !bit;
    }
}

pub(crate) fn parse_margin_container(container: &OoxmlElement) -> PartialMarginsPt {
    let read_side = |primary: &str, alt: Option<&str>| -> Option<f64> {
        let el = find_wml_child(container, primary)
            .or_else(|| alt.and_then(|name| find_wml_child(container, name)))?;
        if el.wml_attr("type") == Some("nil") {
            return Some(0.0);
        }
        let raw = el.wml_attr("w")?;
        let tw = parse_twips_measure(raw)?;
        (tw >= 0).then(|| clamp_pt(Twips(tw).to_points().value()))
    };
    PartialMarginsPt {
        top: read_side("top", None),
        left: read_side("left", Some("start")),
        bottom: read_side("bottom", None),
        right: read_side("right", Some("end")),
    }
}

pub(super) fn parse_default_tab_stop_pt(settings_root: Option<&OoxmlElement>) -> f64 {
    let twips = settings_root
        .and_then(|root| find_wml_child(root, "defaultTabStop"))
        .and_then(|el| el.wml_attr("val"))
        .and_then(parse_twips_measure)
        .filter(|&v| v > 0)
        .unwrap_or(DEFAULT_TAB_STOP_TWIPS);
    Twips(twips).to_points().value()
}

pub(super) fn parse_theme_east_asia_lang(settings_root: Option<&OoxmlElement>) -> Option<String> {
    settings_root
        .and_then(|root| find_wml_child(root, "themeFontLang"))
        .and_then(|el| el.wml_attr("eastAsia"))
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "x-none")
        .map(ToOwned::to_owned)
}

pub(super) fn parse_kinsoku_settings(settings_root: Option<&OoxmlElement>) -> KinsokuSettings {
    let Some(root) = settings_root else {
        return KinsokuSettings::default();
    };
    let mut out = KinsokuSettings::default();
    for child in &root.children {
        let Some(el) = child.as_element() else {
            continue;
        };
        if el.namespace != XmlNamespace::Wml {
            continue;
        }
        match el.local_name.as_ref() {
            "strictFirstAndLastChars" => {
                out.strict_first_and_last_chars = el.wml_attr("val").is_none_or(on_off_str);
            }
            "noLineBreaksBefore"
                if out.no_line_breaks_before.len() < MAX_KINSOKU_SETTINGS_ENTRIES =>
            {
                push_kinsoku_entry(el, &mut out.no_line_breaks_before);
            }
            "noLineBreaksAfter"
                if out.no_line_breaks_after.len() < MAX_KINSOKU_SETTINGS_ENTRIES =>
            {
                push_kinsoku_entry(el, &mut out.no_line_breaks_after);
            }
            _ => {}
        }
    }
    out
}

pub(super) fn push_kinsoku_entry(el: &OoxmlElement, target: &mut Vec<(Option<String>, String)>) {
    let Some(val) = el.wml_attr("val") else {
        return;
    };
    let bounded_val: String = val.chars().take(MAX_KINSOKU_CHARS_LEN).collect();
    let lang = el
        .wml_attr("lang")
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty() && s != "x-none");
    target.push((lang, bounded_val));
}

pub(super) fn lookup_kinsoku_list<'a>(
    entries: &'a [(Option<String>, String)],
    locale: CjkLocale,
    lang_tag: Option<&str>,
) -> Option<&'a str> {
    if entries.is_empty() {
        return None;
    }
    if let Some(tag) = lang_tag
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
    {
        if let Some((_, v)) = entries
            .iter()
            .find(|(l, _)| l.as_deref() == Some(tag.as_str()))
        {
            return Some(v.as_str());
        }
        let primary = tag.split('-').next().unwrap_or("");
        if let Some((_, v)) = entries.iter().find(|(l, _)| {
            l.as_deref()
                .is_some_and(|k| k == primary || k.split('-').next() == Some(primary))
        }) {
            return Some(v.as_str());
        }
    }
    if locale != CjkLocale::Generic
        && let Some((_, v)) = entries
            .iter()
            .find(|(l, _)| l.as_deref().and_then(CjkLocale::from_lang_tag) == Some(locale))
    {
        return Some(v.as_str());
    }
    entries
        .iter()
        .find(|(l, _)| l.is_none())
        .map(|(_, v)| v.as_str())
}

pub(super) fn hash_kinsoku_settings(h: &mut Sha256, ks: &KinsokuSettings) {
    h.update([u8::from(ks.strict_first_and_last_chars)]);
    for list in [&ks.no_line_breaks_before, &ks.no_line_breaks_after] {
        h.update((list.len() as u64).to_le_bytes());
        for (lang, val) in list {
            hash_opt_str(h, lang.as_deref());
            hash_opt_str(h, Some(val.as_str()));
        }
    }
}

pub(crate) fn find_wml_child<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml(local))
        .map(Arc::as_ref)
}

pub(crate) fn last_wml_child<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    elem.children
        .iter()
        .rev()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml(local))
        .map(Arc::as_ref)
}

pub(crate) fn effective_pr_for_mode<'a>(
    direct_pr: Option<&'a OoxmlElement>,
    change_local: &str,
    container_local: &str,
    mode: MarkupViewMode,
) -> Option<&'a OoxmlElement> {
    let pr = direct_pr?;
    if mode == MarkupViewMode::Original
        && let Some(pr_change) = last_wml_child(pr, change_local)
    {
        return find_wml_child(pr_change, container_local);
    }
    Some(pr)
}

pub(crate) fn effective_pr_for_mode_arc(
    direct_pr: Option<&Arc<OoxmlElement>>,
    change_local: &str,
    container_local: &str,
    mode: MarkupViewMode,
) -> Option<Arc<OoxmlElement>> {
    let pr = direct_pr?;
    if mode == MarkupViewMode::Original
        && let Some(pr_change) = last_wml_child(pr, change_local)
    {
        return pr_change
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml(container_local))
            .cloned();
    }
    Some(Arc::clone(pr))
}

pub(crate) fn effective_p_pr_for_mode(
    direct_p_pr: Option<&OoxmlElement>,
    mode: MarkupViewMode,
) -> Option<&OoxmlElement> {
    effective_pr_for_mode(direct_p_pr, "pPrChange", "pPr", mode)
}

pub(crate) fn effective_r_pr_for_mode(
    direct_r_pr: Option<&OoxmlElement>,
    mode: MarkupViewMode,
) -> Option<&OoxmlElement> {
    effective_pr_for_mode(direct_r_pr, "rPrChange", "rPr", mode)
}

pub(crate) fn effective_tbl_pr_for_mode(
    direct_tbl_pr: Option<&OoxmlElement>,
    mode: MarkupViewMode,
) -> Option<&OoxmlElement> {
    effective_pr_for_mode(direct_tbl_pr, "tblPrChange", "tblPr", mode)
}

pub(crate) fn effective_tr_pr_for_mode(
    direct_tr_pr: Option<&OoxmlElement>,
    mode: MarkupViewMode,
) -> Option<&OoxmlElement> {
    effective_pr_for_mode(direct_tr_pr, "trPrChange", "trPr", mode)
}

pub(crate) fn effective_tbl_pr_ex_for_mode(
    direct_tbl_pr_ex: Option<&OoxmlElement>,
    mode: MarkupViewMode,
) -> Option<&OoxmlElement> {
    effective_pr_for_mode(direct_tbl_pr_ex, "tblPrExChange", "tblPrEx", mode)
}

pub(crate) fn effective_tc_pr_for_mode(
    direct_tc_pr: Option<&OoxmlElement>,
    mode: MarkupViewMode,
) -> Option<&OoxmlElement> {
    effective_pr_for_mode(direct_tc_pr, "tcPrChange", "tcPr", mode)
}

pub(crate) fn effective_tc_pr_for_mode_arc(
    direct_tc_pr: Option<&Arc<OoxmlElement>>,
    mode: MarkupViewMode,
) -> Option<Arc<OoxmlElement>> {
    effective_pr_for_mode_arc(direct_tc_pr, "tcPrChange", "tcPr", mode)
}

pub(crate) fn effective_tbl_grid_for_mode(
    direct_tbl_grid: Option<&OoxmlElement>,
    mode: MarkupViewMode,
) -> Option<&OoxmlElement> {
    effective_pr_for_mode(direct_tbl_grid, "tblGridChange", "tblGrid", mode)
}

pub(super) fn parse_positive_u32_attr(prop: &OoxmlProperty, attr: &str) -> Option<u32> {
    let raw = prop.attributes.get(attr)?;
    let val = raw.parse::<u32>().ok()?;
    (val > 0).then_some(val)
}

pub(super) fn parse_nonneg_u32_attr(prop: &OoxmlProperty, attr: &str) -> Option<u32> {
    prop.attributes.get(attr)?.parse::<u32>().ok()
}

pub(super) fn parse_signed_i32_attr(prop: &OoxmlProperty, attr: &str) -> Option<i32> {
    parse_i32(prop.attributes.get(attr)?)
}

pub(super) fn parse_fit_text_prop(prop: &OoxmlProperty) -> Option<FitTextSpec> {
    let raw_val = prop.attributes.get("val")?;
    let twips = parse_twips_measure(raw_val)?;
    if twips <= 0 {
        return None;
    }
    let width_pt = Twips(twips.clamp(1, 63_360)).to_points().value() as f32;
    let id = parse_signed_i32_attr(prop, "id");
    Some(FitTextSpec { width_pt, id })
}

pub(super) fn parse_east_asian_layout_prop(prop: &OoxmlProperty) -> EastAsianLayoutSpec {
    let id = parse_signed_i32_attr(prop, "id");
    let combine = prop
        .attributes
        .get("combine")
        .is_some_and(|raw| on_off_str(raw));
    let combine_brackets = prop
        .attributes
        .get("combineBrackets")
        .and_then(|raw| CombineBrackets::from_wml(raw))
        .unwrap_or(CombineBrackets::None);
    let vert = prop
        .attributes
        .get("vert")
        .is_some_and(|raw| on_off_str(raw));
    let vert_compress = prop
        .attributes
        .get("vertCompress")
        .is_some_and(|raw| on_off_str(raw));
    EastAsianLayoutSpec {
        id,
        combine,
        combine_brackets,
        vert,
        vert_compress,
    }
}

pub(super) fn parse_i32(raw: &str) -> Option<i32> {
    raw.trim().parse::<i32>().ok()
}

pub(crate) fn parse_twips_measure(raw: &str) -> Option<i32> {
    let trimmed = raw.trim();
    if let Ok(v) = trimmed.parse::<i32>() {
        return Some(v);
    }
    if let Some(pt_str) = trimmed.strip_suffix("pt")
        && let Ok(pt) = pt_str.trim().parse::<f64>()
        && pt.is_finite()
    {
        return Some((pt * 20.0).round() as i32);
    }
    if trimmed.contains('.')
        && let Ok(f) = trimmed.parse::<f64>()
        && f.is_finite()
    {
        return Some(f.round().clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32);
    }
    None
}

pub(crate) fn clamp_pt(pt: f64) -> f64 {
    if !pt.is_finite() || pt <= 0.0 {
        0.0
    } else {
        pt.min(MAX_PARAGRAPH_SPACING_PT)
    }
}

pub(crate) fn clamp_signed_pt(pt: f64) -> f64 {
    if !pt.is_finite() {
        0.0
    } else {
        pt.clamp(-MAX_PARAGRAPH_SPACING_PT, MAX_PARAGRAPH_SPACING_PT)
    }
}

pub(super) fn hash_props(hasher: &mut Sha256, props: &[OoxmlProperty]) {
    hasher.update((props.len() as u64).to_le_bytes());
    for prop in props {
        hasher.update((prop.local_name.len() as u64).to_le_bytes());
        hasher.update(prop.local_name.as_bytes());
        hasher.update((prop.attributes.len() as u64).to_le_bytes());
        for (k, v) in &prop.attributes {
            hasher.update((k.len() as u64).to_le_bytes());
            hasher.update(k.as_bytes());
            hasher.update((v.len() as u64).to_le_bytes());
            hasher.update(v.as_bytes());
        }
    }
}

pub(super) fn resolve_line_spacing(
    line_twips: Option<i32>,
    line_rule: Option<LineSpacingRule>,
) -> LineSpacing {
    let Some(tw) = line_twips else {
        return LineSpacing::default();
    };
    let rule = line_rule.unwrap_or(LineSpacingRule::Auto);
    match rule {
        LineSpacingRule::Auto if tw > 0 => LineSpacing {
            rule,
            value: f64::from(tw).min(132.0 * 240.0),
        },
        LineSpacingRule::Exact | LineSpacingRule::AtLeast => {
            let pt = Twips(tw).to_points().value();
            if pt > 0.0 {
                LineSpacing {
                    rule,
                    value: pt.min(132.0 * 12.0),
                }
            } else {
                LineSpacing::default()
            }
        }
        _ => LineSpacing::default(),
    }
}

pub(super) fn hash_opt_str(hasher: &mut Sha256, value: Option<&str>) {
    match value {
        Some(s) => {
            hasher.update([1u8]);
            hasher.update((s.len() as u64).to_le_bytes());
            hasher.update(s.as_bytes());
        }
        None => hasher.update([0u8]),
    }
}

pub(super) fn hash_opt_u32(hasher: &mut Sha256, value: Option<u32>) {
    match value {
        Some(v) => {
            hasher.update([1u8]);
            hasher.update(v.to_le_bytes());
        }
        None => hasher.update([0u8]),
    }
}

pub(super) fn hash_opt_bool(hasher: &mut Sha256, value: Option<bool>) {
    let tag = match value {
        None => 0u8,
        Some(false) => 1u8,
        Some(true) => 2u8,
    };
    hasher.update([tag]);
}

pub(super) fn hash_border_writes(hasher: &mut Sha256, borders: &[BorderEdgeWrite]) {
    hasher.update((borders.len() as u64).to_le_bytes());
    for b in borders {
        hasher.update([b.edge as u8]);
        hasher.update((b.val.len() as u64).to_le_bytes());
        hasher.update(b.val.as_bytes());
        hash_opt_u32(hasher, b.size_eighths_pt);
        hash_opt_u32(hasher, b.space_pt);
        hash_opt_str(hasher, b.color.as_deref());
        hash_opt_str(hasher, b.theme_color.as_deref());
        hash_opt_str(hasher, b.theme_tint.as_deref());
        hash_opt_str(hasher, b.theme_shade.as_deref());
        hash_opt_bool(hasher, b.shadow);
        hash_opt_bool(hasher, b.frame);
    }
}

pub(super) fn hash_tab_edits(hasher: &mut Sha256, tabs: &[TabEdit]) {
    hasher.update((tabs.len() as u64).to_le_bytes());
    for t in tabs {
        hasher.update(t.position_twips.to_le_bytes());
        hasher.update([t.alignment as u8, t.leader as u8]);
    }
}

pub(super) fn hash_opentype_and_vars(
    hasher: &mut Sha256,
    ot: &OpenTypeFeatureSettings,
    vars: &[FontVariationCoord],
) {
    match ot.ligatures {
        None => hasher.update([0u8]),
        Some(lig) => hasher.update([1u8, lig as u8]),
    }
    hasher.update([ot.num_form as u8, ot.num_spacing as u8]);
    hash_opt_bool(hasher, ot.contextual_alternates);
    hasher.update(ot.masked_stylistic_sets().to_le_bytes());
    hasher.update((vars.len() as u64).to_le_bytes());
    for coord in vars {
        hasher.update(coord.tag);
        let clean = if coord.value == 0.0 {
            0.0_f32
        } else {
            coord.value
        };
        hasher.update(clean.to_bits().to_le_bytes());
    }
}

pub(super) fn hash_doc_defaults(hasher: &mut Sha256, defaults: &DocDefaults) {
    hash_props(hasher, &defaults.p_pr);
    hash_border_writes(hasher, &defaults.p_borders);
    hash_tab_edits(hasher, &defaults.tabs);
    hash_props(hasher, &defaults.r_pr);
    hash_opentype_and_vars(hasher, &defaults.opentype, &defaults.variations);
    if let Some(fx) = &defaults.text_effects {
        hasher.update([0xF1]);
        fx.update_hash(&mut Sha256EffectSink(hasher));
    }
}

pub(super) fn hash_table_border_writes(hasher: &mut Sha256, borders: &[TableBorderWrite]) {
    hasher.update((borders.len() as u64).to_le_bytes());
    for b in borders {
        hasher.update([b.edge as u8]);
        hasher.update((b.val.len() as u64).to_le_bytes());
        hasher.update(b.val.as_bytes());
        hash_opt_u32(hasher, b.size_eighths_pt);
        hash_opt_u32(hasher, b.space_pt);
        hash_opt_str(hasher, b.color.as_deref());
        hash_opt_str(hasher, b.theme_color.as_deref());
        hash_opt_str(hasher, b.theme_tint.as_deref());
        hash_opt_str(hasher, b.theme_shade.as_deref());
        hash_opt_bool(hasher, b.shadow);
        hash_opt_bool(hasher, b.frame);
    }
}

pub(super) fn hash_partial_margins(hasher: &mut Sha256, mar: &PartialMarginsPt) {
    for side in [mar.top, mar.left, mar.bottom, mar.right] {
        match side {
            Some(v) => {
                hasher.update([1u8]);
                hasher.update(v.to_bits().to_le_bytes());
            }
            None => hasher.update([0u8]),
        }
    }
}

pub(super) const fn table_style_region_rank(region: TableStyleRegion) -> u8 {
    match region {
        TableStyleRegion::WholeTable => 0,
        TableStyleRegion::FirstRow => 1,
        TableStyleRegion::LastRow => 2,
        TableStyleRegion::FirstCol => 3,
        TableStyleRegion::LastCol => 4,
        TableStyleRegion::Band1Vert => 5,
        TableStyleRegion::Band2Vert => 6,
        TableStyleRegion::Band1Horz => 7,
        TableStyleRegion::Band2Horz => 8,
        TableStyleRegion::NeCell => 9,
        TableStyleRegion::NwCell => 10,
        TableStyleRegion::SeCell => 11,
        TableStyleRegion::SwCell => 12,
    }
}

pub(super) fn hash_cond_tc_mar(
    hasher: &mut Sha256,
    cond_tc_mar: &[(TableStyleRegion, PartialMarginsPt)],
) {
    let mut ordered: Vec<(u8, PartialMarginsPt)> = cond_tc_mar
        .iter()
        .map(|(region, mar)| (table_style_region_rank(*region), *mar))
        .collect();
    ordered.sort_by_key(|(rank, _)| *rank);
    hasher.update((ordered.len() as u64).to_le_bytes());
    for (rank, mar) in &ordered {
        hasher.update([*rank]);
        hash_partial_margins(hasher, mar);
    }
}

pub(super) fn hash_style_entry(hasher: &mut Sha256, id: &str, entry: &StyleEntry) {
    hasher.update((id.len() as u64).to_le_bytes());
    hasher.update(id.as_bytes());
    hasher.update([
        entry.def.kind as u8,
        u8::from(entry.def.is_default),
        match entry.def.redact {
            None => 0u8,
            Some(false) => 1u8,
            Some(true) => 2u8,
        },
    ]);
    hash_opt_str(hasher, entry.def.based_on.as_deref());
    hash_props(hasher, &entry.def.p_pr);
    hash_border_writes(hasher, &entry.def.p_borders);
    hash_tab_edits(hasher, &entry.tabs);
    hash_opt_str(hasher, entry.num_id.as_deref());
    hash_opt_u32(hasher, entry.ilvl.map(u32::from));
    hash_props(hasher, &entry.def.r_pr);
    hash_opentype_and_vars(hasher, &entry.r_pr_opentype, &entry.r_pr_variations);
    if let Some(fx) = &entry.r_pr_text_effects {
        hasher.update([0xF2]);
        fx.update_hash(&mut Sha256EffectSink(hasher));
    }
    if !entry.cond_r_pr_effects.is_empty() {
        let mut ordered: Vec<(u8, &TextEffectsSpec)> = entry
            .cond_r_pr_effects
            .iter()
            .map(|(reg, fx)| (table_style_region_rank(*reg), fx.as_ref()))
            .collect();
        ordered.sort_by_key(|(rank, _)| *rank);
        hasher.update([0xF3]);
        hasher.update((ordered.len() as u64).to_le_bytes());
        for (rank, fx) in ordered {
            hasher.update([rank]);
            fx.update_hash(&mut Sha256EffectSink(hasher));
        }
    }
    let mut cond_typo: Vec<(u8, &OpenTypeFeatureSettings, &[FontVariationCoord])> = entry
        .cond_r_pr_typo
        .iter()
        .map(|(reg, ot, vars)| (table_style_region_rank(*reg), ot, vars.as_slice()))
        .collect();
    cond_typo.sort_by_key(|(rank, _, _)| *rank);
    hasher.update((cond_typo.len() as u64).to_le_bytes());
    for (rank, ot, vars) in cond_typo {
        hasher.update([rank]);
        hash_opentype_and_vars(hasher, ot, vars);
    }
    hash_props(hasher, &entry.def.tbl_pr);
    hash_table_border_writes(hasher, &entry.def.tbl_borders);
    hash_props(hasher, &entry.def.tr_pr);
    hash_props(hasher, &entry.def.tc_pr);
    hash_table_border_writes(hasher, &entry.def.tc_borders);
    hash_partial_margins(hasher, &entry.table_margins.tbl_cell_mar);
    hash_partial_margins(hasher, &entry.table_margins.tc_mar);
    hash_cond_tc_mar(hasher, &entry.table_margins.cond_tc_mar);
    hasher.update((entry.def.tbl_style_pr.len() as u64).to_le_bytes());
    for cond in &entry.def.tbl_style_pr {
        hasher.update([cond.region as u8]);
        hash_props(hasher, &cond.p_pr);
        hash_props(hasher, &cond.r_pr);
        hash_props(hasher, &cond.tbl_pr);
        hash_table_border_writes(hasher, &cond.tbl_borders);
        hash_props(hasher, &cond.tr_pr);
        hash_props(hasher, &cond.tc_pr);
        hash_table_border_writes(hasher, &cond.tc_borders);
    }
}

/// Normalizes an OOXML `w:lang` / BCP-47 string into canonical `lang` or `lang-REGION` form.
#[must_use]
pub fn normalize_bcp47_tag(raw: &str) -> String {
    LanguageTag::parse(raw).as_str().to_owned()
}

pub(super) fn is_meaningful_lang_attr(raw: &str) -> bool {
    let trimmed = raw.trim();
    !trimmed.is_empty() && !matches!(trimmed.to_ascii_lowercase().as_str(), "und" | "zxx")
}

pub(super) fn lang_val_from_r_pr(props: &[OoxmlProperty]) -> Option<&str> {
    props
        .iter()
        .rev()
        .find(|p| p.local_name == "lang")
        .and_then(|p| p.attributes.get("val"))
        .map(String::as_str)
        .filter(|v| is_meaningful_lang_attr(v))
}

/// Resolves the document's main language from `w:docDefaults`, default paragraph style (`Normal`),
/// `docProps/core.xml` `dc:language`, or `"en-US"`.
#[must_use]
pub fn resolve_document_main_language(pkg: &OoxmlPackage) -> String {
    if let Some(styles_root) = styles_part_id(pkg)
        .and_then(|id| pkg.part(&id))
        .map(|p| p.root.as_ref())
    {
        let defaults = parse_doc_defaults(styles_root, &ThemeCatalog::default());
        if let Some(val) = lang_val_from_r_pr(&defaults.r_pr) {
            return normalize_bcp47_tag(val);
        }
    }

    let styles = list_styles(pkg);
    let default_para = styles
        .iter()
        .find(|s| s.kind == StyleKind::Paragraph && s.is_default)
        .or_else(|| {
            styles
                .iter()
                .find(|s| s.kind == StyleKind::Paragraph && s.style_id == "Normal")
        });
    if let Some(style) = default_para
        && let Some(val) = lang_val_from_r_pr(&style.r_pr)
    {
        return normalize_bcp47_tag(val);
    }

    if let Some(core_lang) = read_core_language(pkg)
        && is_meaningful_lang_attr(&core_lang)
    {
        return normalize_bcp47_tag(&core_lang);
    }

    LanguageTag::en_us().as_str().to_owned()
}

/// Builds concise border badge labels (`BR`, `GB`, `DE`) for normalized BCP-47 tags,
/// disambiguating region collisions (e.g. `FR-CH` / `DE-CH`).
#[must_use]
pub fn build_language_short_badges(tags: &[String]) -> BTreeMap<String, String> {
    let mut entries: Vec<(String, String, String)> = Vec::new();
    let mut seen = BTreeSet::new();
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();

    for raw in tags {
        let parsed = LanguageTag::parse(raw);
        let canonical = parsed.as_str().to_owned();
        if !seen.insert(canonical.clone()) {
            continue;
        }
        let lang_upper = parsed.language().to_ascii_uppercase();
        let (default_badge, disambig_badge) = match parsed.region() {
            Some(region) => (region.to_owned(), format!("{lang_upper}-{region}")),
            None => (lang_upper.clone(), lang_upper),
        };
        *counts.entry(default_badge.clone()).or_insert(0) += 1;
        entries.push((canonical, default_badge, disambig_badge));
    }

    let mut out = BTreeMap::new();
    for (canonical, default_badge, disambig_badge) in entries {
        let badge = if counts.get(&default_badge).copied().unwrap_or(0) > 1 {
            disambig_badge
        } else {
            default_badge
        };
        out.insert(canonical, badge);
    }
    out
}
