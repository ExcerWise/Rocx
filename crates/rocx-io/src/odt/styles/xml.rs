use super::*;

/// Serializes inner elements of `<w:pPr>` in strict ECMA-376 `CT_PPr` order.
///
/// # Errors
///
/// Returns [`IoError::Store`] on invalid XML 1.0 text in attributes.
pub fn write_ppr_inner_xml(
    out: &mut String,
    props: &OdtParaProps,
    p_style: Option<&str>,
    num_pr: Option<(u32, u8)>,
) -> Result<(), IoError> {
    if let Some(style_id) = p_style.filter(|s| !s.is_empty()) {
        let esc = escape_xml_attr(style_id)?;
        let _ = write!(out, r#"<w:pStyle w:val="{esc}"/>"#);
    }
    write_on_off_wml(out, "keepNext", props.keep_next);
    write_on_off_wml(out, "keepLines", props.keep_lines);
    write_on_off_wml(out, "pageBreakBefore", props.break_before_page);
    if let Some(dc) = &props.drop_cap {
        write_frame_pr_xml(out, dc);
    }
    if let Some(widow_ctrl) = effective_widow_control(props.widows, props.orphans) {
        write_on_off_wml(out, "widowControl", Some(widow_ctrl));
    }
    if let Some((num_id, ilvl)) = num_pr {
        let _ = write!(
            out,
            r#"<w:numPr><w:ilvl w:val="{ilvl}"/><w:numId w:val="{num_id}"/></w:numPr>"#
        );
    }
    write_on_off_wml(out, "suppressLineNumbers", props.suppress_line_numbers);
    write_borders_xml(out, "pBdr", &props.borders)?;
    write_shading_xml(out, props.shading_hex.as_deref());
    if let Some(tabs) = &props.tab_stops
        && !tabs.is_empty()
    {
        write_tabs_xml(out, tabs);
    }
    write_on_off_wml(out, "suppressAutoHyphens", props.hyphenate.map(|h| !h));
    write_on_off_wml(out, "bidi", props.bidi_rtl);
    write_para_spacing_xml(out, props);
    write_para_ind_xml(out, props);
    if let Some(jc) = props.align {
        let _ = write!(out, r#"<w:jc w:val="{jc}"/>"#);
    }
    if let Some(lvl) = props.outline_lvl {
        let _ = write!(out, r#"<w:outlineLvl w:val="{lvl}"/>"#);
    }
    Ok(())
}

pub(super) fn write_frame_pr_xml(out: &mut String, dc: &OdtDropCap) {
    let mode = match dc.mode {
        OdtDropCapMode::Dropped => "drop",
        OdtDropCapMode::InMargin => "margin",
    };
    let lines = dc
        .lines
        .clamp(DropCapSpec::MIN_LINES, DropCapSpec::MAX_LINES);
    let hspace = dc.distance_twips.clamp(0, DropCapSpec::MAX_DISTANCE_TWIPS);
    let _ = write!(
        out,
        r#"<w:framePr w:dropCap="{mode}" w:lines="{lines}" w:hSpace="{hspace}" w:wrap="around" w:vAnchor="text" w:hAnchor="text"/>"#
    );
}

/// Serializes `<w:pgBorders>` in canonical `CT_SectPr` format when any visible edge exists.
///
/// # Errors
///
/// Returns [`IoError::Store`] on invalid XML attributes.
pub fn write_pg_borders_xml(out: &mut String, borders: &OdtBorders) -> Result<(), IoError> {
    if !borders.has_visible_border() {
        return Ok(());
    }
    out.push_str(r#"<w:pgBorders w:zOrder="front" w:display="allPages" w:offsetFrom="page">"#);
    for (edge, spec_opt, space) in [
        ("top", &borders.top, borders.space_top_pt),
        ("left", &borders.left, borders.space_left_pt),
        ("bottom", &borders.bottom, borders.space_bottom_pt),
        ("right", &borders.right, borders.space_right_pt),
    ] {
        if let Some(spec) = spec_opt
            && spec.val != "none"
        {
            let esc_col = escape_xml_attr(&spec.color)?;
            let sz = spec.sz_eighths_pt.clamp(1, 255);
            let sp = space.unwrap_or(0).min(31);
            let _ = write!(
                out,
                r#"<w:{edge} w:val="{}" w:sz="{sz}" w:space="{sp}" w:color="{esc_col}"/>"#,
                spec.val
            );
        }
    }
    out.push_str("</w:pgBorders>");
    Ok(())
}

/// Serializes inner elements of `<w:rPr>` in strict ECMA-376 `CT_RPr` order.
///
/// # Errors
///
/// Returns [`IoError::Store`] on invalid XML 1.0 text in font/language strings.
pub fn write_rpr_inner_xml(
    out: &mut String,
    props: &OdtTextProps,
    r_style: Option<&str>,
) -> Result<(), IoError> {
    if let Some(style_id) = r_style.filter(|s| !s.is_empty()) {
        let esc = escape_xml_attr(style_id)?;
        let _ = write!(out, r#"<w:rStyle w:val="{esc}"/>"#);
    }
    write_rfonts_xml(out, props)?;
    write_on_off_wml(out, "b", props.bold);
    write_on_off_wml(out, "bCs", props.bold_cs.or(props.bold));
    write_on_off_wml(out, "i", props.italic);
    write_on_off_wml(out, "iCs", props.italic_cs.or(props.italic));
    write_on_off_wml(out, "caps", props.all_caps);
    write_on_off_wml(out, "smallCaps", props.small_caps);
    match props.strike {
        Some(OdtStrike::None) => {
            out.push_str(r#"<w:strike w:val="0"/><w:dstrike w:val="0"/>"#);
        }
        Some(OdtStrike::Single) => out.push_str("<w:strike/>"),
        Some(OdtStrike::Double) => out.push_str("<w:dstrike/>"),
        None => {}
    }
    write_on_off_wml(out, "vanish", props.vanish);
    if let Some(color) = props.color.as_deref() {
        let esc = escape_xml_attr(color)?;
        let _ = write!(out, r#"<w:color w:val="{esc}"/>"#);
    }
    if let Some(sp) = props.letter_spacing_twips {
        let _ = write!(out, r#"<w:spacing w:val="{sp}"/>"#);
    }
    if let Some(sz) = props.font_size_hp {
        let sz_cs = props.font_size_cs_hp.unwrap_or(sz);
        let _ = write!(out, r#"<w:sz w:val="{sz}"/><w:szCs w:val="{sz_cs}"/>"#);
    } else if let Some(sz_cs) = props.font_size_cs_hp {
        let _ = write!(out, r#"<w:szCs w:val="{sz_cs}"/>"#);
    }
    if let Some(OdtTextBg::Highlight(name)) = &props.highlight_or_bg {
        let _ = write!(out, r#"<w:highlight w:val="{name}"/>"#);
    } else if let Some(OdtTextBg::None) = &props.highlight_or_bg {
        out.push_str(r#"<w:highlight w:val="none"/>"#);
    }
    if let Some(ul) = &props.underline {
        let val = odf_underline_to_ooxml(
            Some(ul.spec.style),
            ul.spec.line_type,
            ul.spec.width,
            ul.spec.skip_whitespace.then_some("skip-white-space"),
        );
        if let Some(color) = ul.color_hex.as_deref()
            && val != "none"
        {
            let _ = write!(out, r#"<w:u w:val="{val}" w:color="{color}"/>"#);
        } else {
            let _ = write!(out, r#"<w:u w:val="{val}"/>"#);
        }
    }
    if let Some(OdtTextBg::Shading(fill)) = &props.highlight_or_bg {
        let _ = write!(
            out,
            r#"<w:shd w:val="clear" w:color="auto" w:fill="{fill}"/>"#
        );
    }
    if let Some(va) = props.vert_align {
        let tok = match va {
            OdtVertAlign::Baseline => "baseline",
            OdtVertAlign::Superscript => "superscript",
            OdtVertAlign::Subscript => "subscript",
        };
        let _ = write!(out, r#"<w:vertAlign w:val="{tok}"/>"#);
    }
    write_lang_xml(out, props)?;
    Ok(())
}

/// Serializes inner `<w:tblPr>` properties in `CT_TblPrBase` order.
///
/// # Errors
///
/// Returns [`IoError::Store`] on invalid XML 1.0 text.
pub fn write_tbl_pr_inner_xml(out: &mut String, props: &OdtTableProps) -> Result<(), IoError> {
    if let Some(w) = props.width_twips {
        let clamped = w.max(0);
        let _ = write!(out, r#"<w:tblW w:w="{clamped}" w:type="dxa"/>"#);
    } else if let Some(pct) = props.rel_width_pct_50 {
        let _ = write!(out, r#"<w:tblW w:w="{pct}" w:type="pct"/>"#);
    }
    if let Some(jc) = props.align {
        let _ = write!(out, r#"<w:jc w:val="{jc}"/>"#);
    }
    if let Some(ind) = props.margin_left_twips {
        let _ = write!(out, r#"<w:tblInd w:w="{ind}" w:type="dxa"/>"#);
    }
    write_borders_xml(out, "tblBorders", &props.borders)?;
    write_shading_xml(out, props.shading_hex.as_deref());
    Ok(())
}

/// Serializes `<w:pBdr>`, `<w:tblBorders>`, or `<w:tcBorders>` when any border edge is present.
///
/// # Errors
///
/// Returns [`IoError::Store`] on invalid XML attributes.
pub fn write_borders_xml(
    out: &mut String,
    container_local: &str,
    borders: &OdtBorders,
) -> Result<(), IoError> {
    if borders.top.is_none()
        && borders.left.is_none()
        && borders.bottom.is_none()
        && borders.right.is_none()
    {
        return Ok(());
    }
    let _ = write!(out, "<w:{container_local}>");
    for (edge, spec_opt, space) in [
        ("top", &borders.top, borders.space_top_pt),
        ("left", &borders.left, borders.space_left_pt),
        ("bottom", &borders.bottom, borders.space_bottom_pt),
        ("right", &borders.right, borders.space_right_pt),
    ] {
        if let Some(spec) = spec_opt {
            let esc_col = escape_xml_attr(&spec.color)?;
            if spec.val == "none" {
                let _ = write!(out, r#"<w:{edge} w:val="none"/>"#);
            } else {
                let sp = space.unwrap_or(0);
                let _ = write!(
                    out,
                    r#"<w:{edge} w:val="{}" w:sz="{}" w:space="{sp}" w:color="{esc_col}"/>"#,
                    spec.val, spec.sz_eighths_pt
                );
            }
        }
    }
    let _ = write!(out, "</w:{container_local}>");
    Ok(())
}

pub(super) fn write_rfonts_xml(out: &mut String, props: &OdtTextProps) -> Result<(), IoError> {
    if props.font_family.is_none()
        && props.font_family_ea.is_none()
        && props.font_family_cs.is_none()
    {
        return Ok(());
    }
    out.push_str("<w:rFonts");
    if let Some(latin) = props.font_family.as_deref() {
        let esc = escape_xml_attr(latin)?;
        let _ = write!(out, r#" w:ascii="{esc}" w:hAnsi="{esc}""#);
    }
    if let Some(ea) = props.font_family_ea.as_deref() {
        let esc = escape_xml_attr(ea)?;
        let _ = write!(out, r#" w:eastAsia="{esc}""#);
    }
    if let Some(cs) = props.font_family_cs.as_deref() {
        let esc = escape_xml_attr(cs)?;
        let _ = write!(out, r#" w:cs="{esc}""#);
    }
    out.push_str("/>");
    Ok(())
}

pub(super) fn write_lang_xml(out: &mut String, props: &OdtTextProps) -> Result<(), IoError> {
    if props.language.is_none() && props.language_ea.is_none() && props.language_cs.is_none() {
        return Ok(());
    }
    out.push_str("<w:lang");
    if let Some(val) = props.language.as_deref() {
        let esc = escape_xml_attr(val)?;
        let _ = write!(out, r#" w:val="{esc}""#);
    }
    if let Some(ea) = props.language_ea.as_deref() {
        let esc = escape_xml_attr(ea)?;
        let _ = write!(out, r#" w:eastAsia="{esc}""#);
    }
    if let Some(cs) = props.language_cs.as_deref() {
        let esc = escape_xml_attr(cs)?;
        let _ = write!(out, r#" w:bidi="{esc}""#);
    }
    out.push_str("/>");
    Ok(())
}

pub(super) fn write_on_off_wml(out: &mut String, local: &str, val: Option<bool>) {
    match val {
        Some(true) => {
            let _ = write!(out, "<w:{local}/>");
        }
        Some(false) => {
            let _ = write!(out, r#"<w:{local} w:val="0"/>"#);
        }
        None => {}
    }
}

pub(super) fn write_shading_xml(out: &mut String, shading_hex: Option<&str>) {
    match shading_hex {
        Some("nil") => out.push_str(r#"<w:shd w:val="nil"/>"#),
        Some("auto") => {}
        Some(hex) => {
            let _ = write!(
                out,
                r#"<w:shd w:val="clear" w:color="auto" w:fill="{hex}"/>"#
            );
        }
        None => {}
    }
}

pub(super) fn write_tabs_xml(out: &mut String, tabs: &[OdtTabStop]) {
    out.push_str("<w:tabs>");
    for tab in tabs {
        if let Some(leader) = tab.leader {
            let _ = write!(
                out,
                r#"<w:tab w:val="{}" w:leader="{leader}" w:pos="{}"/>"#,
                tab.align, tab.pos_twips
            );
        } else {
            let _ = write!(
                out,
                r#"<w:tab w:val="{}" w:pos="{}"/>"#,
                tab.align, tab.pos_twips
            );
        }
    }
    out.push_str("</w:tabs>");
}

pub(super) fn write_para_spacing_xml(out: &mut String, props: &OdtParaProps) {
    if props.space_before_twips.is_none()
        && props.space_after_twips.is_none()
        && props.line_spacing.is_none()
    {
        return;
    }
    out.push_str("<w:spacing");
    if let Some(before) = props.space_before_twips {
        let _ = write!(out, r#" w:before="{}""#, before.max(0));
    }
    if let Some(after) = props.space_after_twips {
        let _ = write!(out, r#" w:after="{}""#, after.max(0));
    }
    if let Some(ls) = props.line_spacing {
        match ls {
            OdtLineSpacing::Auto(val) => {
                let _ = write!(out, r#" w:line="{val}" w:lineRule="auto""#);
            }
            OdtLineSpacing::ExactTwips(tw) => {
                let _ = write!(out, r#" w:line="{}" w:lineRule="exact""#, tw.max(1));
            }
            OdtLineSpacing::AtLeastTwips(tw) => {
                let _ = write!(out, r#" w:line="{}" w:lineRule="atLeast""#, tw.max(1));
            }
        }
    }
    out.push_str("/>");
}

pub(super) fn write_para_ind_xml(out: &mut String, props: &OdtParaProps) {
    if props.indent_left_twips.is_none()
        && props.indent_right_twips.is_none()
        && props.first_line_twips.is_none()
    {
        return;
    }
    out.push_str("<w:ind");
    if let Some(left) = props.indent_left_twips {
        let _ = write!(out, r#" w:left="{left}""#);
    }
    if let Some(right) = props.indent_right_twips {
        let _ = write!(out, r#" w:right="{right}""#);
    }
    if let Some(first) = props.first_line_twips {
        if first < 0 {
            let _ = write!(out, r#" w:hanging="{}""#, first.saturating_neg());
        } else {
            let _ = write!(out, r#" w:firstLine="{first}""#);
        }
    }
    out.push_str("/>");
}

pub(super) fn effective_widow_control(widows: Option<bool>, orphans: Option<bool>) -> Option<bool> {
    match (widows, orphans) {
        (Some(w), _) => Some(w),
        (None, Some(o)) => Some(o),
        (None, None) => None,
    }
}

pub(super) fn write_default_bullet_abstract_num(xml: &mut String) {
    const BULLETS: [&str; 3] = ["\u{2022}", "o", "\u{25AA}"];
    xml.push_str(
        r#"<w:abstractNum w:abstractNumId="1"><w:multiLevelType w:val="hybridMultilevel"/>"#,
    );
    for lvl in 0..=MAX_LIST_LEVELS_OOXML {
        let left = (u32::from(lvl) + 1) * 720;
        let glyph = BULLETS[usize::from(lvl) % BULLETS.len()];
        let _ = write!(
            xml,
            r#"<w:lvl w:ilvl="{lvl}"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:suff w:val="tab"/><w:lvlText w:val="{glyph}"/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="{left}" w:hanging="360"/></w:pPr></w:lvl>"#
        );
    }
    xml.push_str("</w:abstractNum>");
}

pub(super) fn write_default_decimal_abstract_num(xml: &mut String) {
    xml.push_str(
        r#"<w:abstractNum w:abstractNumId="2"><w:multiLevelType w:val="hybridMultilevel"/>"#,
    );
    for lvl in 0..=MAX_LIST_LEVELS_OOXML {
        let left = (u32::from(lvl) + 1) * 720;
        let placeholder = usize::from(lvl) + 1;
        let _ = write!(
            xml,
            r#"<w:lvl w:ilvl="{lvl}"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:suff w:val="tab"/><w:lvlText w:val="%{placeholder}."/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="{left}" w:hanging="360"/></w:pPr></w:lvl>"#
        );
    }
    xml.push_str("</w:abstractNum>");
}

pub(super) fn write_odt_abstract_num(
    xml: &mut String,
    list_style: &OdtListStyle,
    abstract_num_id: u32,
) -> Result<(), IoError> {
    let _ = write!(
        xml,
        r#"<w:abstractNum w:abstractNumId="{abstract_num_id}"><w:multiLevelType w:val="multilevel"/>"#
    );
    for ilvl in 0..=MAX_LIST_LEVELS_OOXML {
        let lvl = list_style.levels.get(&ilvl).cloned().unwrap_or_else(|| {
            let fallback_fmt = list_style
                .levels
                .values()
                .next()
                .map_or("decimal", |first| first.num_fmt);
            OdtListLevel {
                level: ilvl,
                num_fmt: fallback_fmt,
                indent_left_twips: (i32::from(ilvl) + 1) * 720,
                ..OdtListLevel::default()
            }
        });
        let lvl_text = build_ooxml_lvl_text(&lvl);
        let esc_text = escape_xml_attr(&lvl_text)?;
        let _ = write!(
            xml,
            r#"<w:lvl w:ilvl="{ilvl}"><w:start w:val="{}"/><w:numFmt w:val="{}"/><w:suff w:val="{}"/><w:lvlText w:val="{esc_text}"/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="{}" w:hanging="{}"/></w:pPr>"#,
            lvl.start_value, lvl.num_fmt, lvl.suff, lvl.indent_left_twips, lvl.hanging_twips
        );
        if let Some(tp) = &lvl.text_props {
            let mut rpr = String::new();
            write_rpr_inner_xml(&mut rpr, tp, None)?;
            if !rpr.is_empty() {
                let _ = write!(xml, "<w:rPr>{rpr}</w:rPr>");
            }
        }
        xml.push_str("</w:lvl>");
    }
    xml.push_str("</w:abstractNum>");
    Ok(())
}

pub(super) fn build_ooxml_lvl_text(lvl: &OdtListLevel) -> String {
    if lvl.num_fmt == "bullet" {
        return lvl.bullet_char.clone();
    }
    if lvl.num_fmt == "none" {
        return String::new();
    }
    let current = lvl.level.saturating_add(1);
    let count = lvl.display_levels.clamp(1, current);
    let start = current.saturating_sub(count).saturating_add(1);
    let mut placeholders = String::new();
    for idx in start..=current {
        if !placeholders.is_empty() {
            placeholders.push('.');
        }
        let _ = write!(placeholders, "%{idx}");
    }
    format!("{}{placeholders}{}", lvl.prefix, lvl.suffix)
}

pub(super) fn merge_auto_text_delta(
    target: &mut OdtTextProps,
    overlay: &OdtTextProps,
    prev_hp: u32,
) {
    let mut resolved = overlay.clone();
    if let Some(raw) = &overlay.font_size_raw {
        resolved.font_size_hp = resolve_font_size_hp(raw, prev_hp);
    }
    if let Some(raw_cs) = &overlay.font_size_cs_raw {
        resolved.font_size_cs_hp = resolve_font_size_hp(raw_cs, prev_hp);
    }
    target.merge_from(&resolved, prev_hp);
}

pub(super) fn resolve_font_size_hp(raw: &str, base_hp: u32) -> Option<u32> {
    resolve_odf_length_half_points(raw, base_hp).map(|hp| hp.clamp(2, 1440))
}

pub(super) fn element_children(elem: &RawXmlElement) -> impl Iterator<Item = &RawXmlElement> {
    elem.children.iter().filter_map(|n| match n {
        RawXmlNode::Element(ce) => Some(ce),
        RawXmlNode::Text(_) => None,
    })
}

pub(super) fn odf_attr<'a>(elem: &'a RawXmlElement, ns: &str, local: &str) -> Option<&'a str> {
    elem.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == local && a.namespace.as_str() == ns)
        .map(|a| a.value.as_ref())
}

pub(super) fn push_style_warning(
    warnings: &mut Vec<ImportWarning>,
    part: Option<&str>,
    message: impl Into<String>,
) {
    if warnings.len() >= 256 {
        return;
    }
    warnings.push(ImportWarning {
        kind: ImportWarningKind::Repair,
        part: part.map(str::to_owned),
        message: message.into(),
    });
}

pub(super) fn hyphenation_from_para(pp: &OdtParaProps) -> OdtHyphenationProps {
    OdtHyphenationProps {
        hyphenate: pp.hyphenate,
        remain_char_count: pp.hyphenation_remain_char_count,
        push_char_count: pp.hyphenation_push_char_count,
        ladder_count: pp.hyphenation_ladder_count,
    }
}

pub(super) fn apply_hyphenation_attr(
    hyph: &mut OdtHyphenationProps,
    ns: &str,
    local: &str,
    val: &str,
    warnings: &mut Vec<ImportWarning>,
) -> bool {
    if ns != ODF_FO_NS {
        return false;
    }
    match local {
        "hyphenate" => {
            match val.trim() {
                "true" => hyph.hyphenate = Some(true),
                "false" => hyph.hyphenate = Some(false),
                other => push_style_warning(
                    warnings,
                    None,
                    format!("ignored invalid ODT fo:hyphenate value `{other}`"),
                ),
            }
            true
        }
        "hyphenation-remain-char-count" => {
            hyph.remain_char_count = parse_clamped_edge_chars(local, val, warnings);
            true
        }
        "hyphenation-push-char-count" => {
            hyph.push_char_count = parse_clamped_edge_chars(local, val, warnings);
            true
        }
        "hyphenation-ladder-count" => {
            hyph.ladder_count = parse_clamped_ladder_count(val, warnings);
            true
        }
        _ => false,
    }
}

pub(super) fn parse_clamped_edge_chars(
    attr_name: &str,
    raw: &str,
    warnings: &mut Vec<ImportWarning>,
) -> Option<u8> {
    let min_v = i32::from(HyphenationSettings::MIN_EDGE_CHARS);
    let max_v = i32::from(HyphenationSettings::MAX_EDGE_CHARS);
    match raw.trim().parse::<i32>() {
        Ok(v) if (min_v..=max_v).contains(&v) => Some(v as u8),
        Ok(v) => {
            let clamped = v.clamp(min_v, max_v) as u8;
            push_style_warning(
                warnings,
                None,
                format!("clamped out-of-range ODT fo:{attr_name} `{v}` to `{clamped}`"),
            );
            Some(clamped)
        }
        Err(_) => {
            push_style_warning(
                warnings,
                None,
                format!("ignored non-numeric ODT fo:{attr_name} `{raw}`"),
            );
            None
        }
    }
}

pub(super) fn parse_clamped_ladder_count(
    raw: &str,
    warnings: &mut Vec<ImportWarning>,
) -> Option<u16> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("no-limit") {
        return Some(0);
    }
    let max_v = i32::from(HyphenationSettings::MAX_CONSECUTIVE_LIMIT);
    match trimmed.parse::<i32>() {
        Ok(v) if (0..=max_v).contains(&v) => Some(v as u16),
        Ok(v) => {
            let clamped = v.clamp(0, max_v) as u16;
            push_style_warning(
                warnings,
                None,
                format!(
                    "clamped out-of-range ODT fo:hyphenation-ladder-count `{v}` to `{clamped}`"
                ),
            );
            Some(clamped)
        }
        Err(_) => {
            push_style_warning(
                warnings,
                None,
                format!("ignored invalid ODT fo:hyphenation-ladder-count `{raw}`"),
            );
            None
        }
    }
}
