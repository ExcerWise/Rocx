use super::{
    Arc, BTreeMap, BTreeSet, BorderEdgeName, BorderEdgeWrite, CNF_ATTRS, CNF_VAL_BITS, DocDefaults,
    DropCapLayoutSpec, DropCapMode, DropCapSpec, FrameAlign, FrameHAnchor, FrameHeightRule,
    FrameVAnchor, FrameWrap, LegacyTableFilter, MAX_BORDER_SPACE_PT, MAX_BORDER_WIDTH_PT,
    MAX_STYLE_ID_LEN, OoxmlElement, OoxmlProperty, RUN_FLAG_CS_LANE_APPLIED, ResolvedBorderEdge,
    ResolvedFramePr, ResolvedRunStyle, RgbColor, ShadingPattern, ShadingPatternSpec, StyleKind,
    StyleXmlExtras, TABLE_CONDITION_PRECEDENCE, TOGGLE_BIT_B, TOGGLE_BIT_I, TabEdit,
    TabStopAlignment, TabStopLeader, TableCellStyleContext, TableStyleRegion, ThemeCatalog,
    XmlNamespace, find_wml_child, on_off_str, parse_margin_container, parse_positive_u32_attr,
    parse_twips_measure, parse_w14_text_effects, read_rpr_opentype, read_rpr_variations, set_flag,
};

pub(super) fn apply_tbl_look_attr(elem: &OoxmlElement, name: &str, target: &mut bool) {
    if let Some(raw) = elem.wml_attr(name) {
        *target = !matches!(raw, "0" | "false" | "off");
    }
}

pub(super) fn restore_latin_lane(style: &mut ResolvedRunStyle) {
    style.flags &= !RUN_FLAG_CS_LANE_APPLIED;
    if let Some(ex) = style.extras.as_mut() {
        let ex_mut = Arc::make_mut(ex);
        style.font_family = ex_mut.latin_lane_font.take();
        style.font_family_east_asia = ex_mut.latin_lane_font_east_asia.take();
        if let Some(sz) = ex_mut.latin_lane_size_pt.take() {
            style.font_size_pt = sz;
        }
        set_flag(
            &mut style.toggle_values,
            TOGGLE_BIT_B,
            ex_mut.latin_lane_bold,
        );
        set_flag(
            &mut style.toggle_values,
            TOGGLE_BIT_I,
            ex_mut.latin_lane_italic,
        );
        ex_mut.latin_lane_bold = false;
        ex_mut.latin_lane_italic = false;
    }
}

pub(super) fn apply_cs_lane(style: &mut ResolvedRunStyle) {
    let latin_font = style.font_family.clone();
    let latin_ea_font = style.font_family_east_asia.clone();
    let latin_size = style.font_size_pt;
    let latin_bold = style.is_bold();
    let latin_italic = style.is_italic();

    let cs_font: Arc<str> = style
        .font_family_cs()
        .map(Arc::from)
        .unwrap_or_else(|| Arc::from("Times New Roman"));
    let cs_size = style.font_size_cs_pt();
    let cs_bold = style.is_bold_cs();
    let cs_italic = style.is_italic_cs();

    let ex = style.extras_mut();
    ex.latin_lane_font = latin_font;
    ex.latin_lane_font_east_asia = latin_ea_font;
    ex.latin_lane_size_pt = Some(latin_size);
    ex.latin_lane_bold = latin_bold;
    ex.latin_lane_italic = latin_italic;

    style.font_family = Some(cs_font.clone());
    style.font_family_east_asia = Some(cs_font);
    style.font_size_pt = cs_size;
    set_flag(&mut style.toggle_values, TOGGLE_BIT_B, cs_bold);
    set_flag(&mut style.toggle_values, TOGGLE_BIT_I, cs_italic);
    style.flags |= RUN_FLAG_CS_LANE_APPLIED;
}

pub(super) fn active_table_regions(ctx: &TableCellStyleContext<'_>) -> Vec<TableStyleRegion> {
    let mut regions = vec![TableStyleRegion::WholeTable];
    if ctx.row_count == 0 || ctx.col_count == 0 {
        return regions;
    }
    let last_row_idx = ctx.row_count - 1;
    let last_col_idx = ctx.col_count - 1;
    let is_first_row = ctx.tbl_look.first_row && ctx.row_index == 0;
    let is_last_row = ctx.tbl_look.last_row && ctx.row_index == last_row_idx;
    let is_first_col = ctx.tbl_look.first_col && ctx.col_index == 0;
    let is_last_col = ctx.tbl_look.last_col && ctx.col_index == last_col_idx;

    if !ctx.tbl_look.no_v_band && !is_first_col && !is_last_col {
        let adj_col = ctx.col_index - usize::from(ctx.tbl_look.first_col);
        regions.push(if adj_col.is_multiple_of(2) {
            TableStyleRegion::Band1Vert
        } else {
            TableStyleRegion::Band2Vert
        });
    }
    if !ctx.tbl_look.no_h_band && !is_first_row && !is_last_row {
        let adj_row = ctx.row_index - usize::from(ctx.tbl_look.first_row);
        regions.push(if adj_row.is_multiple_of(2) {
            TableStyleRegion::Band1Horz
        } else {
            TableStyleRegion::Band2Horz
        });
    }
    if is_first_col {
        regions.push(TableStyleRegion::FirstCol);
    }
    if is_last_col {
        regions.push(TableStyleRegion::LastCol);
    }
    if is_first_row {
        regions.push(TableStyleRegion::FirstRow);
    }
    if is_last_row {
        regions.push(TableStyleRegion::LastRow);
    }
    if is_first_row && is_first_col {
        regions.push(TableStyleRegion::NwCell);
    }
    if is_first_row && is_last_col {
        regions.push(TableStyleRegion::NeCell);
    }
    if is_last_row && is_first_col {
        regions.push(TableStyleRegion::SwCell);
    }
    if is_last_row && is_last_col {
        regions.push(TableStyleRegion::SeCell);
    }
    regions
}

pub(crate) fn read_cnf_style_into(cnf: &OoxmlElement, into: &mut BTreeSet<u8>, allow_clear: bool) {
    if let Some(val) = cnf.wml_attr("val") {
        for (idx, ch) in val.chars().take(CNF_VAL_BITS.len()).enumerate() {
            if ch == '1' {
                into.insert(CNF_VAL_BITS[idx] as u8);
            }
        }
    }
    for &(attr_name, region) in &CNF_ATTRS {
        if let Some(raw) = cnf.wml_attr(attr_name) {
            if on_off_str(raw) {
                into.insert(region as u8);
            } else if allow_clear {
                into.remove(&(region as u8));
            }
        }
    }
}

pub(crate) fn merge_cnf_style_regions(
    base: &[TableStyleRegion],
    cnf: &OoxmlElement,
) -> Vec<TableStyleRegion> {
    let mut active: BTreeSet<u8> = base.iter().map(|r| *r as u8).collect();
    read_cnf_style_into(cnf, &mut active, true);
    TABLE_CONDITION_PRECEDENCE
        .iter()
        .copied()
        .filter(|r| active.contains(&(*r as u8)))
        .collect()
}

pub(super) fn parse_doc_defaults(styles_root: &OoxmlElement, theme: &ThemeCatalog) -> DocDefaults {
    let mut defaults = DocDefaults::default();
    let Some(dd) = find_wml_child(styles_root, "docDefaults") else {
        return defaults;
    };
    if let Some(ppr_def) = find_wml_child(dd, "pPrDefault")
        && let Some(ppr) = find_wml_child(ppr_def, "pPr")
    {
        defaults.p_pr = extract_simple_wml_props(ppr, &["pBdr", "tabs", "pPrChange"]);
        if let Some(pbdr) = find_wml_child(ppr, "pBdr") {
            defaults.p_borders = parse_p_bdr_element(pbdr);
        }
        if let Some(tabs) = find_wml_child(ppr, "tabs") {
            defaults.tabs = parse_tabs_element(tabs);
        }
    }
    if let Some(rpr_def) = find_wml_child(dd, "rPrDefault")
        && let Some(rpr) = find_wml_child(rpr_def, "rPr")
    {
        defaults.r_pr = extract_simple_wml_props(rpr, &["rPrChange"]);
        defaults.opentype = read_rpr_opentype(rpr);
        defaults.variations = read_rpr_variations(rpr);
        defaults.text_effects = parse_w14_text_effects(rpr, theme).map(Arc::new);
    }
    defaults
}

pub(super) fn collect_style_xml_extras(
    styles_root: &OoxmlElement,
    theme: &ThemeCatalog,
) -> BTreeMap<String, StyleXmlExtras> {
    let mut map = BTreeMap::new();
    for node in &styles_root.children {
        let Some(elem) = node.as_element() else {
            continue;
        };
        if !elem.is_wml("style") {
            continue;
        }
        let Some(id) = elem.wml_attr("styleId") else {
            continue;
        };
        if !is_valid_style_id(id) {
            continue;
        }
        let mut extras = StyleXmlExtras::default();
        if let Some(ppr) = find_wml_child(elem, "pPr") {
            if let Some(tabs) = find_wml_child(ppr, "tabs") {
                extras.tabs = parse_tabs_element(tabs);
            }
            if let Some(num_pr) = find_wml_child(ppr, "numPr") {
                let (num_id, ilvl) = parse_num_pr_element(num_pr);
                extras.num_id = num_id;
                extras.ilvl = ilvl;
            }
        }
        if let Some(tbl_pr) = find_wml_child(elem, "tblPr")
            && let Some(mar) = find_wml_child(tbl_pr, "tblCellMar")
        {
            extras.table_margins.tbl_cell_mar = parse_margin_container(mar);
        }
        if let Some(tc_pr) = find_wml_child(elem, "tcPr")
            && let Some(mar) = find_wml_child(tc_pr, "tcMar")
        {
            extras.table_margins.tc_mar = parse_margin_container(mar);
        }
        if let Some(r_pr) = find_wml_child(elem, "rPr") {
            extras.r_pr_opentype = read_rpr_opentype(r_pr);
            extras.r_pr_variations = read_rpr_variations(r_pr);
            extras.r_pr_text_effects = parse_w14_text_effects(r_pr, theme).map(Arc::new);
        }
        for child in &elem.children {
            let Some(ce) = child.as_element() else {
                continue;
            };
            if ce.is_wml("tblStylePr")
                && let Some(region) = ce.wml_attr("type").and_then(TableStyleRegion::from_wml_str)
            {
                if let Some(tc_pr) = find_wml_child(ce, "tcPr")
                    && let Some(mar) = find_wml_child(tc_pr, "tcMar")
                {
                    extras
                        .table_margins
                        .cond_tc_mar
                        .push((region, parse_margin_container(mar)));
                }
                if let Some(r_pr) = find_wml_child(ce, "rPr") {
                    let ot = read_rpr_opentype(r_pr);
                    let vars = read_rpr_variations(r_pr);
                    if !ot.is_default() || !vars.is_empty() {
                        extras.cond_r_pr_typo.push((region, ot, vars));
                    }
                    if let Some(fx) = parse_w14_text_effects(r_pr, theme) {
                        extras.cond_r_pr_effects.push((region, Arc::new(fx)));
                    }
                }
            }
        }
        map.insert(id.to_owned(), extras);
    }
    map
}

pub(super) fn update_default_style_id(
    kind: StyleKind,
    style_id: &str,
    is_default: bool,
    default_p: &mut Option<String>,
    default_c: &mut Option<String>,
    default_t: &mut Option<String>,
) {
    let slot = match kind {
        StyleKind::Paragraph => default_p,
        StyleKind::Character => default_c,
        StyleKind::Table => default_t,
        StyleKind::Numbering => return,
    };
    if is_default {
        *slot = Some(style_id.to_owned());
    } else if slot.as_deref() == Some(style_id) {
        *slot = None;
    }
}

pub(super) fn parse_frame_pr_drop_cap(prop: &OoxmlProperty) -> Option<DropCapLayoutSpec> {
    let mode = match prop.attributes.get("dropCap").map(String::as_str) {
        Some("drop") => DropCapMode::Dropped,
        Some("margin") => DropCapMode::InMargin,
        _ => return None,
    };
    let lines = prop
        .attributes
        .get("lines")
        .and_then(|v| v.parse::<u8>().ok())
        .unwrap_or(DropCapSpec::DEFAULT_LINES)
        .clamp(DropCapSpec::MIN_LINES, DropCapSpec::MAX_LINES);
    let distance_pt = prop
        .attributes
        .get("hSpace")
        .and_then(|v| parse_twips_measure(v))
        .map(|tw| (f64::from(tw) / 20.0).clamp(0.0, 72.0))
        .unwrap_or(0.0);
    Some(DropCapLayoutSpec {
        mode,
        lines,
        distance_pt,
    })
}

pub(super) fn parse_frame_align(raw: &str) -> Option<FrameAlign> {
    match raw {
        "left" => Some(FrameAlign::Left),
        "center" => Some(FrameAlign::Center),
        "right" => Some(FrameAlign::Right),
        "top" => Some(FrameAlign::Top),
        "bottom" => Some(FrameAlign::Bottom),
        "inside" => Some(FrameAlign::Inside),
        "outside" => Some(FrameAlign::Outside),
        "inline" => Some(FrameAlign::Inline),
        _ => None,
    }
}

pub(super) fn merge_frame_pr_props(
    base: Option<&ResolvedFramePr>,
    prop: &OoxmlProperty,
) -> Option<ResolvedFramePr> {
    let has_non_dropcap_attr = prop.attributes.keys().any(|k| k != "dropCap");
    if base.is_none() && !has_non_dropcap_attr {
        return None;
    }
    let mut out = base.cloned().unwrap_or_default();
    if let Some(w_raw) = prop.attributes.get("w")
        && let Some(tw) = parse_twips_measure(w_raw)
    {
        out.width_pt = (tw > 0).then(|| (f64::from(tw) / 20.0).min(2000.0));
    }
    if let Some(h_raw) = prop.attributes.get("h")
        && let Some(tw) = parse_twips_measure(h_raw)
    {
        out.height_pt = (tw > 0).then(|| (f64::from(tw) / 20.0).min(2000.0));
    }
    if let Some(rule) = prop.attributes.get("hRule").map(String::as_str) {
        out.h_rule = match rule {
            "atLeast" => FrameHeightRule::AtLeast,
            "exact" => FrameHeightRule::Exact,
            _ => FrameHeightRule::Auto,
        };
    }
    if let Some(hs) = prop
        .attributes
        .get("hSpace")
        .and_then(|v| parse_twips_measure(v))
    {
        out.h_space_pt = (f64::from(hs) / 20.0).clamp(0.0, 288.0);
    }
    if let Some(vs) = prop
        .attributes
        .get("vSpace")
        .and_then(|v| parse_twips_measure(v))
    {
        out.v_space_pt = (f64::from(vs) / 20.0).clamp(0.0, 288.0);
    }
    if let Some(wrap) = prop.attributes.get("wrap").map(String::as_str) {
        out.wrap = match wrap {
            "around" => FrameWrap::Around,
            "notBeside" => FrameWrap::NotBeside,
            "none" => FrameWrap::None,
            "through" => FrameWrap::Through,
            "tight" => FrameWrap::Tight,
            _ => FrameWrap::Auto,
        };
    }
    if let Some(ha) = prop.attributes.get("hAnchor").map(String::as_str) {
        out.h_anchor = match ha {
            "page" => FrameHAnchor::Page,
            "margin" => FrameHAnchor::Margin,
            _ => FrameHAnchor::Text,
        };
    }
    if let Some(va) = prop.attributes.get("vAnchor").map(String::as_str) {
        out.v_anchor = match va {
            "page" => FrameVAnchor::Page,
            "margin" => FrameVAnchor::Margin,
            _ => FrameVAnchor::Text,
        };
    }
    if let Some(x_raw) = prop.attributes.get("x")
        && let Some(tw) = parse_twips_measure(x_raw)
    {
        out.x_pt = Some((f64::from(tw) / 20.0).clamp(-2000.0, 2000.0));
        out.x_align = None;
    }
    if let Some(xa) = prop
        .attributes
        .get("xAlign")
        .and_then(|v| parse_frame_align(v))
    {
        out.x_align = Some(xa);
    }
    if let Some(y_raw) = prop.attributes.get("y")
        && let Some(tw) = parse_twips_measure(y_raw)
    {
        out.y_pt = Some((f64::from(tw) / 20.0).clamp(-2000.0, 2000.0));
        out.y_align = None;
    }
    if let Some(ya) = prop
        .attributes
        .get("yAlign")
        .and_then(|v| parse_frame_align(v))
    {
        out.y_align = Some(ya);
    }
    if let Some(lock) = prop.attributes.get("anchorLock").map(String::as_str) {
        out.lock_anchor = !matches!(lock, "0" | "false" | "off");
    }
    Some(out)
}

pub(crate) fn extract_simple_wml_props(
    container: &OoxmlElement,
    skip: &[&str],
) -> Vec<OoxmlProperty> {
    let mut out = Vec::new();
    for node in &container.children {
        let Some(ce) = node.as_element() else {
            continue;
        };
        if ce.namespace != XmlNamespace::Wml || skip.contains(&ce.local_name.as_ref()) {
            continue;
        }
        if !ce.children.is_empty() {
            continue;
        }
        let mut attributes = BTreeMap::new();
        for attr in &ce.attributes {
            if attr.namespace == XmlNamespace::Wml || attr.namespace == XmlNamespace::None {
                attributes.insert(
                    attr.local_name.as_ref().to_owned(),
                    attr.value.as_ref().to_owned(),
                );
            }
        }
        out.push(OoxmlProperty {
            local_name: ce.local_name.as_ref().to_owned(),
            attributes,
        });
    }
    out
}

pub(crate) fn parse_tabs_element(tabs_el: &OoxmlElement) -> Vec<TabEdit> {
    let mut out = Vec::new();
    for node in &tabs_el.children {
        let Some(tab) = node.as_element() else {
            continue;
        };
        if !tab.is_wml("tab") {
            continue;
        }
        let Some(pos) = tab.wml_attr("pos").and_then(parse_twips_measure) else {
            continue;
        };
        let Some(alignment) = tab.wml_attr("val").and_then(TabStopAlignment::from_wml) else {
            continue;
        };
        let leader = tab
            .wml_attr("leader")
            .map(TabStopLeader::from_wml)
            .unwrap_or(TabStopLeader::None);
        out.push(TabEdit {
            position_twips: pos,
            alignment,
            leader,
        });
    }
    out
}

pub(super) fn parse_num_pr_element(num_pr: &OoxmlElement) -> (Option<String>, Option<u8>) {
    let num_id = find_wml_child(num_pr, "numId")
        .and_then(|e| e.wml_attr("val"))
        .map(str::to_owned);
    let ilvl = find_wml_child(num_pr, "ilvl")
        .and_then(|e| e.wml_attr("val"))
        .and_then(|v| v.parse::<u8>().ok())
        .filter(|lvl| *lvl <= 8);
    (num_id, ilvl)
}

pub(super) fn parse_p_bdr_element(pbdr: &OoxmlElement) -> Vec<BorderEdgeWrite> {
    let mut out = Vec::new();
    for node in &pbdr.children {
        let Some(ce) = node.as_element() else {
            continue;
        };
        if ce.namespace != XmlNamespace::Wml {
            continue;
        }
        let edge = match ce.local_name.as_ref() {
            "top" => BorderEdgeName::Top,
            "left" | "start" => BorderEdgeName::Left,
            "bottom" => BorderEdgeName::Bottom,
            "right" | "end" => BorderEdgeName::Right,
            "between" => BorderEdgeName::Between,
            "bar" => BorderEdgeName::Bar,
            _ => continue,
        };
        let Some(val) = ce.wml_attr("val") else {
            continue;
        };
        let mut write = BorderEdgeWrite::new(edge, val);
        write.size_eighths_pt = ce.wml_attr("sz").and_then(|v| v.parse::<u32>().ok());
        write.space_pt = ce.wml_attr("space").and_then(|v| v.parse::<u32>().ok());
        write.color = ce.wml_attr("color").map(str::to_owned);
        write.theme_color = ce.wml_attr("themeColor").map(str::to_owned);
        write.theme_tint = ce.wml_attr("themeTint").map(str::to_owned);
        write.theme_shade = ce.wml_attr("themeShade").map(str::to_owned);
        write.shadow = ce.wml_attr("shadow").map(on_off_str);
        write.frame = ce.wml_attr("frame").map(on_off_str);
        out.push(write);
    }
    out
}

pub(crate) fn parse_border_from_element(
    el: &OoxmlElement,
    theme: Option<&ThemeCatalog>,
) -> Option<ResolvedBorderEdge> {
    let mut attrs = BTreeMap::new();
    for attr in &el.attributes {
        if matches!(attr.namespace, XmlNamespace::Wml | XmlNamespace::None) {
            attrs.insert(attr.local_name.to_string(), attr.value.to_string());
        }
    }
    parse_border_from_map(&attrs, theme)
}

pub(crate) fn parse_border_from_map(
    attrs: &BTreeMap<String, String>,
    theme: Option<&ThemeCatalog>,
) -> Option<ResolvedBorderEdge> {
    let val = attrs.get("val")?;
    if matches!(val.as_str(), "nil" | "none") {
        return None;
    }
    let width_pt = attrs
        .get("sz")
        .and_then(|v| v.parse::<u32>().ok())
        .map_or(0.5, |e| {
            (f64::from(e) / 8.0).clamp(0.5, MAX_BORDER_WIDTH_PT)
        });
    let space_pt = attrs
        .get("space")
        .and_then(|v| v.parse::<u32>().ok())
        .map_or(0.0, |s| f64::from(s).clamp(0.0, MAX_BORDER_SPACE_PT));
    let color = attrs
        .get("themeColor")
        .and_then(|tc| {
            theme.and_then(|t| {
                t.resolve_color_with_modifiers(
                    tc,
                    attrs.get("themeTint").map(String::as_str),
                    attrs.get("themeShade").map(String::as_str),
                )
            })
        })
        .or_else(|| attrs.get("color").and_then(|c| RgbColor::from_hex(c)));
    let shadow = attrs.get("shadow").is_some_and(|s| on_off_str(s));
    Some(ResolvedBorderEdge {
        val: Arc::from(val.as_str()),
        color,
        width_pt,
        space_pt,
        shadow,
    })
}

pub(super) fn resolve_wml_color_attr(
    prop: &OoxmlProperty,
    theme: &ThemeCatalog,
) -> Option<RgbColor> {
    if let Some(theme_slot) = prop.attributes.get("themeColor")
        && let Some(rgb) = theme.resolve_color_with_modifiers(
            theme_slot,
            prop.attributes.get("themeTint").map(String::as_str),
            prop.attributes.get("themeShade").map(String::as_str),
        )
    {
        return Some(rgb);
    }
    prop.attributes
        .get("val")
        .and_then(|v| RgbColor::from_hex(v))
}

pub(crate) fn resolve_shading_full(
    attrs: &BTreeMap<String, String>,
    theme: Option<&ThemeCatalog>,
) -> (Option<RgbColor>, Option<ShadingPatternSpec>) {
    let val = attrs.get("val").map(String::as_str).unwrap_or("clear");
    if val == "nil" || val == "none" {
        return (None, None);
    }

    let bg = attrs
        .get("themeFill")
        .and_then(|slot| {
            theme.and_then(|t| {
                t.resolve_color_with_modifiers(
                    slot,
                    attrs.get("themeFillTint").map(String::as_str),
                    attrs.get("themeFillShade").map(String::as_str),
                )
            })
        })
        .or_else(|| attrs.get("fill").and_then(|f| RgbColor::from_hex(f)));

    let fg = attrs
        .get("themeColor")
        .and_then(|slot| {
            theme.and_then(|t| {
                t.resolve_color_with_modifiers(
                    slot,
                    attrs.get("themeTint").map(String::as_str),
                    attrs.get("themeShade").map(String::as_str),
                )
            })
        })
        .or_else(|| attrs.get("color").and_then(|c| RgbColor::from_hex(c)));

    if val == "clear" {
        return (bg, None);
    }
    if val == "solid" {
        return (Some(fg.unwrap_or(RgbColor::new(0, 0, 0))), None);
    }
    if let Some(pct_frac) = parse_shd_pct_fraction(val) {
        let bg_rgb = bg.unwrap_or(RgbColor::new(255, 255, 255));
        let fg_rgb = fg.unwrap_or(RgbColor::new(0, 0, 0));
        let blend = |a: u8, b: u8| -> u8 {
            ((f64::from(a) * (1.0 - pct_frac) + f64::from(b) * pct_frac)
                .round()
                .clamp(0.0, 255.0)) as u8
        };
        return (
            Some(RgbColor::new(
                blend(bg_rgb.r, fg_rgb.r),
                blend(bg_rgb.g, fg_rgb.g),
                blend(bg_rgb.b, fg_rgb.b),
            )),
            None,
        );
    }
    if let Some(pat) = parse_shading_pattern(val) {
        let bg_rgb = bg.unwrap_or(RgbColor::new(255, 255, 255));
        let fg_rgb = fg.unwrap_or(RgbColor::new(0, 0, 0));
        return (
            Some(bg_rgb),
            Some(ShadingPatternSpec {
                pattern: pat,
                fg_color: fg_rgb,
            }),
        );
    }
    (bg, None)
}

pub(super) fn parse_shd_pct_fraction(val: &str) -> Option<f64> {
    let raw = val.strip_prefix("pct")?;
    let frac = match raw {
        "12" => 0.125,
        "37" => 0.375,
        "62" => 0.625,
        "87" => 0.875,
        _ => (raw.parse::<f64>().ok()? / 100.0).clamp(0.0, 1.0),
    };
    Some(frac)
}

pub(super) fn parse_shading_pattern(val: &str) -> Option<ShadingPattern> {
    match val {
        "horzStripe" => Some(ShadingPattern::HorzStripe),
        "vertStripe" => Some(ShadingPattern::VertStripe),
        "diagStripe" => Some(ShadingPattern::DiagStripe),
        "reverseDiagStripe" => Some(ShadingPattern::ReverseDiagStripe),
        "horzCross" => Some(ShadingPattern::HorzCross),
        "diagCross" => Some(ShadingPattern::DiagCross),
        "thinHorzStripe" => Some(ShadingPattern::ThinHorzStripe),
        "thinVertStripe" => Some(ShadingPattern::ThinVertStripe),
        "thinDiagStripe" => Some(ShadingPattern::ThinDiagStripe),
        "thinReverseDiagStripe" => Some(ShadingPattern::ThinReverseDiagStripe),
        "thinHorzCross" => Some(ShadingPattern::ThinHorzCross),
        "thinDiagCross" => Some(ShadingPattern::ThinDiagCross),
        _ => None,
    }
}

pub(super) fn should_drop_legacy_default_run_prop(
    prop: &OoxmlProperty,
    filter: LegacyTableFilter,
) -> bool {
    let drop_sz = prop.local_name == "sz" && filter.drop_sz;
    let drop_sz_cs = prop.local_name == "szCs" && filter.drop_sz_cs;
    if !drop_sz && !drop_sz_cs {
        return false;
    }
    matches!(
        prop.attributes.get("val").map(String::as_str),
        Some("22" | "24")
    )
}

pub(super) fn props_have_positive_sz(props: &[OoxmlProperty], local_name: &str) -> bool {
    props
        .iter()
        .any(|p| p.local_name == local_name && parse_positive_u32_attr(p, "val").is_some())
}

pub(super) fn style_id_from_props<'a>(
    props: &'a [OoxmlProperty],
    local_name: &str,
) -> Option<&'a str> {
    let mut out: Option<&'a str> = None;
    for prop in props {
        if prop.local_name == local_name {
            let val = prop.attributes.get("val").map(String::as_str);
            out = val.filter(|id| is_valid_style_id(id));
        }
    }
    out
}

pub(super) fn is_valid_style_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_STYLE_ID_LEN && !id.chars().any(char::is_control)
}

pub(super) fn resolve_font_slot<'a>(
    theme_token: Option<&'a str>,
    explicit: Option<&'a str>,
    theme: &'a ThemeCatalog,
) -> Option<&'a str> {
    if let Some(tok) = theme_token
        && let Some(resolved) = theme.resolve_font(tok)
    {
        return Some(resolved);
    }
    if let Some(exp) = explicit {
        return Some(theme.resolve_font(exp).unwrap_or(exp));
    }
    None
}
