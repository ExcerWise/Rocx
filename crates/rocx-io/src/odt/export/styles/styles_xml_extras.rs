use super::*;

pub(super) fn take_opt_clone<T: Clone>(dst: &mut Option<T>, src: &Option<T>) {
    if src.is_some() {
        dst.clone_from(src);
    }
}

pub(super) fn write_bcp47_odf(
    out: &mut String,
    tag: Option<&str>,
    attr_names: (&str, &str),
    warnings: &mut WarningCollector,
) -> Result<(), IoError> {
    let Some(raw) = tag.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    let mut parts = raw.split('-');
    let Some(lang) = parts.next().filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    let esc_l = esc_attr(lang, warnings)?;
    let _ = write!(out, r#" {}="{esc_l}""#, attr_names.0);
    if let Some(country) = parts.next().filter(|s| s.len() == 2 || s.len() == 3) {
        let esc_c = esc_attr(country, warnings)?;
        let _ = write!(out, r#" {}="{esc_c}""#, attr_names.1);
    }
    Ok(())
}

pub(super) fn write_odf_drop_cap_xml(
    out: &mut String,
    dc: &OdtDropCap,
    warnings: &mut WarningCollector,
) -> Result<(), IoError> {
    let lines = dc
        .lines
        .clamp(DropCapSpec::MIN_LINES, DropCapSpec::MAX_LINES);
    let length = dc
        .char_count
        .clamp(DropCapSpec::MIN_CHARS, DropCapSpec::MAX_CHARS);
    let dist = twips_to_odf_pt(dc.distance_twips.clamp(0, DropCapSpec::MAX_DISTANCE_TWIPS));
    let _ = write!(
        out,
        r#"<style:drop-cap style:lines="{lines}" style:length="{length}" style:distance="{dist}""#
    );
    if let Some(sname) = dc.style_name.as_deref().filter(|s| !s.is_empty()) {
        let esc = esc_attr(sname, warnings)?;
        let _ = write!(out, r#" style:style-name="{esc}""#);
    }
    out.push_str("/>");
    Ok(())
}

pub(super) fn write_named_para_style(
    out: &mut String,
    def: &StyleDefinition,
    odf_name: &str,
    tabs: &[OdfTabStopOut],
    ctx: &mut NamedStyleCtx<'_>,
) -> Result<(), IoError> {
    let esc_name = esc_attr(odf_name, ctx.warnings)?;
    let display = if def.name.is_empty() {
        odf_name
    } else {
        def.name.as_str()
    };
    let esc_disp = esc_attr(display, ctx.warnings)?;
    let _ = write!(
        out,
        r#"<style:style style:name="{esc_name}" style:display-name="{esc_disp}" style:family="paragraph""#
    );
    if let Some(based_on) = &def.based_on
        && let Some(parent_odf) = ctx.name_map.get(based_on)
        && parent_odf != odf_name
    {
        let esc_parent = esc_attr(parent_odf, ctx.warnings)?;
        let _ = write!(out, r#" style:parent-style-name="{esc_parent}""#);
    }
    if let Some(next_id) = &def.next
        && let Some(next_odf) = ctx.name_map.get(next_id)
    {
        let esc_next = esc_attr(next_odf, ctx.warnings)?;
        let _ = write!(out, r#" style:next-style-name="{esc_next}""#);
    }
    let p_spec = OdfParaStyleSpec::from_props(&def.p_pr, &def.p_borders, tabs, ctx.theme);
    if let Some(lvl) = p_spec
        .outline_lvl
        .map(|l| l.saturating_add(1))
        .or_else(|| heading_level_1based(&def.style_id))
    {
        let _ = write!(out, r#" style:default-outline-level="{lvl}""#);
    }

    let mut t_spec = OdfTextStyleSpec::from_props(&def.r_pr, ctx.theme);
    if t_spec.hyphenate.is_none()
        && let Some(sup) = p_spec.suppress_auto_hyphens
    {
        t_spec.hyphenate = Some(!sup);
    }

    let mut inner = String::new();
    p_spec.write_xml(&mut inner, ctx.warnings)?;
    t_spec.write_xml(&mut inner, ctx.fonts, ctx.warnings)?;
    if inner.is_empty() {
        out.push_str("/>");
    } else {
        let _ = write!(out, ">{inner}</style:style>");
    }
    Ok(())
}

pub(super) fn write_named_char_style(
    out: &mut String,
    def: &StyleDefinition,
    odf_name: &str,
    ctx: &mut NamedStyleCtx<'_>,
) -> Result<(), IoError> {
    let esc_name = esc_attr(odf_name, ctx.warnings)?;
    let display = if def.name.is_empty() {
        odf_name
    } else {
        def.name.as_str()
    };
    let esc_disp = esc_attr(display, ctx.warnings)?;
    let _ = write!(
        out,
        r#"<style:style style:name="{esc_name}" style:display-name="{esc_disp}" style:family="text""#
    );
    if let Some(based_on) = &def.based_on
        && let Some(parent_odf) = ctx.name_map.get(based_on).filter(|s| !s.is_empty())
        && parent_odf != odf_name
    {
        let esc_parent = esc_attr(parent_odf, ctx.warnings)?;
        let _ = write!(out, r#" style:parent-style-name="{esc_parent}""#);
    }
    let t_spec = OdfTextStyleSpec::from_props(&def.r_pr, ctx.theme);
    let mut inner = String::new();
    t_spec.write_xml(&mut inner, ctx.fonts, ctx.warnings)?;
    if inner.is_empty() {
        out.push_str("/>");
    } else {
        let _ = write!(out, ">{inner}</style:style>");
    }
    Ok(())
}

pub(super) fn build_style_maps(defs: &[StyleDefinition]) -> StyleNameMaps {
    let mut para_map = BTreeMap::new();
    let mut char_map = BTreeMap::new();
    let mut table_styles = BTreeMap::new();
    let mut default_table_style_id = None;

    let mut used_para = BTreeSet::new();
    let mut used_char = BTreeSet::new();

    for def in defs {
        match def.kind {
            StyleKind::Paragraph => {
                if let Some(wk) = well_known_para_odf_name(&def.style_id)
                    && used_para.insert(wk.to_owned())
                {
                    para_map.insert(def.style_id.clone(), wk.to_owned());
                }
            }
            StyleKind::Character => {
                if def.style_id == "DefaultParagraphFont" {
                    char_map.insert(def.style_id.clone(), String::new());
                } else if let Some(wk) = well_known_char_odf_name(&def.style_id)
                    && used_char.insert(wk.to_owned())
                {
                    char_map.insert(def.style_id.clone(), wk.to_owned());
                }
            }
            StyleKind::Table => {
                if def.is_default {
                    default_table_style_id = Some(def.style_id.clone());
                }
                table_styles.insert(def.style_id.clone(), def.clone());
            }
            StyleKind::Numbering => {}
        }
    }

    for def in defs {
        match def.kind {
            StyleKind::Paragraph if !para_map.contains_key(&def.style_id) => {
                let base = sanitize_odf_ncname(&def.style_id, "S");
                let unique = deduplicate_name(&base, &mut used_para);
                para_map.insert(def.style_id.clone(), unique);
            }
            StyleKind::Character if !char_map.contains_key(&def.style_id) => {
                let base = sanitize_odf_ncname(&def.style_id, "C");
                let unique = deduplicate_name(&base, &mut used_char);
                char_map.insert(def.style_id.clone(), unique);
            }
            _ => {}
        }
    }

    StyleNameMaps {
        para_map,
        char_map,
        table_styles,
        default_table_style_id,
    }
}

pub(super) fn well_known_para_odf_name(style_id: &str) -> Option<&'static str> {
    match style_id {
        "Normal" => Some("Standard"),
        "BodyText" => Some("Text_20_body"),
        "Heading1" => Some("Heading_20_1"),
        "Heading2" => Some("Heading_20_2"),
        "Heading3" => Some("Heading_20_3"),
        "Heading4" => Some("Heading_20_4"),
        "Heading5" => Some("Heading_20_5"),
        "Heading6" => Some("Heading_20_6"),
        "Heading7" => Some("Heading_20_7"),
        "Heading8" => Some("Heading_20_8"),
        "Heading9" => Some("Heading_20_9"),
        "Title" => Some("Title"),
        "Subtitle" => Some("Subtitle"),
        "Quote" => Some("Quotations"),
        "CodeBlock" => Some("Preformatted_20_Text"),
        "FootnoteText" => Some("Footnote"),
        "EndnoteText" => Some("Endnote"),
        "Header" => Some("Header"),
        "Footer" => Some("Footer"),
        _ => None,
    }
}

pub(super) fn well_known_char_odf_name(style_id: &str) -> Option<&'static str> {
    match style_id {
        "Hyperlink" => Some("Internet_20_link"),
        "FootnoteReference" => Some("Footnote_20_Symbol"),
        "EndnoteReference" => Some("Endnote_20_Symbol"),
        _ => None,
    }
}

pub(super) fn heading_level_1based(style_id: &str) -> Option<u8> {
    let lvl = style_id.strip_prefix("Heading")?.parse::<u8>().ok()?;
    (1..=9).contains(&lvl).then_some(lvl)
}

pub(super) fn deduplicate_name(base: &str, used: &mut BTreeSet<String>) -> String {
    if used.insert(base.to_owned()) {
        return base.to_owned();
    }
    for n in 2u32..100_000 {
        let cand = format!("{base}_{n}");
        if used.insert(cand.clone()) {
            return cand;
        }
    }
    format!("{base}_x")
}

pub(super) fn parse_styles_xml_extras(
    pkg: &OoxmlPackage,
    theme: &ThemeCatalog,
    cascade: &StyleCascade,
) -> StylesXmlExtras {
    let mut def_p = OdfParaStyleSpec::default();
    let mut def_t = OdfTextStyleSpec::default();
    let mut num_links = BTreeMap::new();
    let mut tabs_map = BTreeMap::new();

    let cascade_default = cascade.doc_defaults_run_style();
    if let Some(fam) = cascade_default.font_family.as_deref() {
        def_t.font_latin = Some(fam.to_owned());
    }
    if let Some(ea) = cascade_default.font_family_east_asia.as_deref() {
        def_t.font_ea = Some(ea.to_owned());
    }
    if let Some(cs) = cascade_default.font_family_cs() {
        def_t.font_cs = Some(cs.to_owned());
    }

    let Some(styles_root) = styles_part_id(pkg)
        .and_then(|id| pkg.part(&id))
        .map(|p| &p.root)
    else {
        return StylesXmlExtras {
            doc_defaults_para: def_p,
            doc_defaults_text: def_t,
            style_num_links: num_links,
            style_tabs: tabs_map,
        };
    };

    if let Some(dd) = find_wml_child(styles_root, "docDefaults") {
        if let Some(ppr) = find_wml_child(dd, "pPrDefault").and_then(|d| find_wml_child(d, "pPr")) {
            def_p = OdfParaStyleSpec::from_ppr_elem(ppr, theme, false);
        }
        if let Some(rpr) = find_wml_child(dd, "rPrDefault").and_then(|d| find_wml_child(d, "rPr")) {
            let parsed_t = OdfTextStyleSpec::from_rpr_elem(rpr, theme);
            def_t.merge_from(&parsed_t);
        }
    }

    for st in child_elements(styles_root) {
        if !st.is_wml("style") {
            continue;
        }
        let Some(id) = st.wml_attr("styleId") else {
            continue;
        };
        if let Some(ppr) = find_wml_child(st, "pPr") {
            let parsed = OdfParaStyleSpec::from_ppr_elem(ppr, theme, true);
            if let Some(num_id) = parsed.num_id {
                num_links.insert(id.to_owned(), (num_id, parsed.ilvl));
            }
            if !parsed.tab_stops.is_empty() {
                tabs_map.insert(id.to_owned(), parsed.tab_stops);
            }
        }
    }

    StylesXmlExtras {
        doc_defaults_para: def_p,
        doc_defaults_text: def_t,
        style_num_links: num_links,
        style_tabs: tabs_map,
    }
}

pub(super) fn parse_settings_extras(
    pkg: &OoxmlPackage,
) -> (Option<i32>, Option<String>, Option<String>) {
    let Some(settings_root) = settings_part_id(pkg)
        .and_then(|id| pkg.part(&id))
        .map(|p| &p.root)
    else {
        return (None, None, None);
    };
    let default_tab = find_wml_child(settings_root, "defaultTabStop")
        .and_then(|e| parse_wml_i32(e, "val"))
        .filter(|&v| v > 0);
    let fn_cfg =
        find_wml_child(settings_root, "footnotePr").and_then(|e| build_note_cfg_xml(e, "footnote"));
    let en_cfg =
        find_wml_child(settings_root, "endnotePr").and_then(|e| build_note_cfg_xml(e, "endnote"));
    (default_tab, fn_cfg, en_cfg)
}

pub(super) fn build_note_cfg_xml(elem: &OoxmlElement, note_class: &str) -> Option<String> {
    let mut attrs = format!(r#" text:note-class="{note_class}""#);
    let mut has_any = false;
    if let Some(fmt) = find_wml_child(elem, "numFmt")
        .and_then(|e| e.wml_attr("val"))
        .and_then(ooxml_num_format_to_odf)
        .filter(|s| !s.is_empty())
    {
        let _ = write!(attrs, r#" style:num-format="{fmt}""#);
        has_any = true;
    }
    if let Some(start) = find_wml_child(elem, "numStart")
        .and_then(|e| parse_wml_u32(e, "val"))
        .filter(|&v| v >= 1)
    {
        let _ = write!(attrs, r#" text:start-value="{start}""#);
        has_any = true;
    }
    if let Some(pos) = find_wml_child(elem, "pos").and_then(|e| e.wml_attr("val")) {
        let mapped = match pos {
            "pageBottom" => Some("page"),
            "beneathText" => Some("text"),
            "docEnd" => Some("document"),
            _ => None,
        };
        if let Some(m) = mapped {
            let _ = write!(attrs, r#" text:footnotes-position="{m}""#);
            has_any = true;
        }
    }
    if let Some(rst) = find_wml_child(elem, "numRestart").and_then(|e| e.wml_attr("val")) {
        let mapped = match rst {
            "continuous" => Some("document"),
            "eachSect" => Some("chapter"),
            "eachPage" => Some("page"),
            _ => None,
        };
        if let Some(m) = mapped {
            let _ = write!(attrs, r#" text:start-numbering-at="{m}""#);
            has_any = true;
        }
    }
    has_any.then(|| format!("<text:notes-configuration{attrs}/>"))
}

pub(in super::super) fn wml_attr_map(elem: &OoxmlElement) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for attr in &elem.attributes {
        if attr.namespace == XmlNamespace::Wml || attr.namespace == XmlNamespace::None {
            map.insert(
                attr.local_name.as_ref().to_owned(),
                attr.value.as_ref().to_owned(),
            );
        }
    }
    map
}

pub(super) fn attr_on_off(attrs: &BTreeMap<String, String>) -> bool {
    attrs.get("val").is_none_or(|v| str_on_off(v))
}

pub(in super::super) fn resolve_font_slot<'a>(
    theme_tok: Option<&'a str>,
    explicit: Option<&'a str>,
    theme: &'a ThemeCatalog,
) -> Option<&'a str> {
    if let Some(tok) = theme_tok
        && let Some(resolved) = theme.resolve_font(tok)
    {
        return Some(resolved);
    }
    if let Some(exp) = explicit {
        return Some(theme.resolve_font(exp).unwrap_or(exp));
    }
    None
}

pub(in super::super) fn resolve_wml_color_from_map(
    attrs: &BTreeMap<String, String>,
    theme: &ThemeCatalog,
) -> Option<String> {
    if let Some(slot) = attrs.get("themeColor")
        && let Some(rgb) = theme.resolve_color_with_modifiers(
            slot,
            attrs.get("themeTint").map(String::as_str),
            attrs.get("themeShade").map(String::as_str),
        )
    {
        return Some(rgb.to_hex());
    }
    attrs.get("val").cloned()
}

pub(in super::super) fn resolve_wml_color_attr_key(
    attrs: &BTreeMap<String, String>,
    key: &str,
    theme: &ThemeCatalog,
) -> Option<String> {
    if let Some(slot) = attrs.get("themeColor")
        && let Some(rgb) = theme.resolve_color_with_modifiers(
            slot,
            attrs.get("themeTint").map(String::as_str),
            attrs.get("themeShade").map(String::as_str),
        )
    {
        return Some(rgb.to_hex());
    }
    attrs.get(key).cloned()
}

pub(in super::super) fn resolve_wml_color_from_elem(
    elem: &OoxmlElement,
    key: &str,
    theme: &ThemeCatalog,
) -> Option<String> {
    if let Some(slot) = elem.wml_attr("themeColor")
        && let Some(rgb) = theme.resolve_color_with_modifiers(
            slot,
            elem.wml_attr("themeTint"),
            elem.wml_attr("themeShade"),
        )
    {
        return Some(rgb.to_hex());
    }
    elem.wml_attr(key).map(str::to_owned)
}

pub(in super::super) fn resolve_shading_from_map(
    attrs: &BTreeMap<String, String>,
    theme: &ThemeCatalog,
) -> Option<String> {
    if attrs.get("val").map(String::as_str) == Some("nil") {
        return Some("auto".to_owned());
    }
    if let Some(slot) = attrs.get("themeFill")
        && let Some(rgb) = theme.resolve_color_with_modifiers(
            slot,
            attrs.get("themeFillTint").map(String::as_str),
            attrs.get("themeFillShade").map(String::as_str),
        )
    {
        return Some(rgb.to_hex());
    }
    attrs.get("fill").cloned()
}

/// Emits XML namespace attributes used on ODF `styles.xml` and `content.xml` roots.
pub(in super::super) fn odf_common_xmlns_attrs() -> String {
    format!(
        r#"xmlns:office="{ODF_OFFICE_NS}" xmlns:style="{ODF_STYLE_NS}" xmlns:text="{ODF_TEXT_NS}" xmlns:table="{ODF_TABLE_NS}" xmlns:draw="{ODF_DRAW_NS}" xmlns:fo="{ODF_FO_NS}" xmlns:xlink="{ODF_XLINK_NS}" xmlns:dc="{ODF_DC_NS}" xmlns:meta="{ODF_META_NS}" xmlns:number="{ODF_NUMBER_NS}" xmlns:svg="{ODF_SVG_NS}" xmlns:loext="{ODF_LOEXT_NS}""#
    )
}

pub(in super::super) fn warn_loss(
    warnings: &mut WarningCollector,
    part: Option<&str>,
    msg: impl Into<String>,
) {
    warnings.push(ImportWarning {
        kind: ImportWarningKind::Loss,
        part: part.map(str::to_owned),
        message: msg.into(),
    });
}
