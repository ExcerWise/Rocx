use super::*;

pub(super) fn write_text_run(
    text: &str,
    chp: &DocCharProps,
    fmt: &DocFormattingCatalog,
    out: &mut String,
    warnings: &mut WarningCollector,
) -> Result<(), IoError> {
    let cleaned = sanitize_xml_chars(text, warnings);
    if cleaned.is_empty() {
        return Ok(());
    }
    out.push_str("<w:r>");
    write_rpr_xml(chp, fmt, out);
    let esc = escape_xml(&cleaned)?;
    let _ = write!(out, r#"<w:t xml:space="preserve">{esc}</w:t></w:r>"#);
    Ok(())
}

pub(super) fn write_rfonts_xml(
    ascii: Option<&str>,
    h_ansi: Option<&str>,
    east_asia: Option<&str>,
    cs: Option<&str>,
    out: &mut String,
) {
    fn non_empty_trimmed(opt: Option<&str>) -> Option<&str> {
        opt.map(str::trim).filter(|s| !s.is_empty())
    }
    let ascii = non_empty_trimmed(ascii);
    let h_ansi = non_empty_trimmed(h_ansi);
    let east_asia = non_empty_trimmed(east_asia);
    let cs = non_empty_trimmed(cs);
    if ascii.is_none() && h_ansi.is_none() && east_asia.is_none() && cs.is_none() {
        return;
    }
    out.push_str("<w:rFonts");
    for (attr, val) in [
        ("ascii", ascii),
        ("hAnsi", h_ansi),
        ("eastAsia", east_asia),
        ("cs", cs),
    ] {
        if let Some(name) = val
            && let Ok(esc) = escape_xml_attr(name)
        {
            let _ = write!(out, r#" w:{attr}="{esc}""#);
        }
    }
    out.push_str("/>");
}

pub(super) fn build_settings_xml(dop: DocDocumentProps) -> String {
    let has_compat = dop.no_tab_hang_ind
        || dop.space_for_ul
        || dop.balance_sbcs_dbcs
        || dop.do_not_leave_backslash_alone
        || dop.ul_trail_space
        || dop.do_not_expand_shift_return;
    if !dop.mirror_margins && dop.default_tab_stop_twips.is_none() && !has_compat {
        return format!(r#"{XML_HEADER}<w:settings xmlns:w="{WML_NS}"/>"#);
    }
    let mut out = format!(r#"{XML_HEADER}<w:settings xmlns:w="{WML_NS}">"#);
    if dop.mirror_margins {
        out.push_str("<w:mirrorMargins/>");
    }
    if let Some(tab) = dop.default_tab_stop_twips {
        let _ = write!(out, r#"<w:defaultTabStop w:val="{tab}"/>"#);
    }
    if has_compat {
        out.push_str("<w:compat>");
        // Strict ECMA-376 CT_Compat child element order:
        if dop.space_for_ul {
            out.push_str("<w:spaceForUL/>");
        }
        if dop.balance_sbcs_dbcs {
            out.push_str("<w:balanceSingleByteDoubleByteWidth/>");
        }
        if dop.do_not_leave_backslash_alone {
            out.push_str("<w:doNotLeaveBackslashAlone/>");
        }
        if dop.ul_trail_space {
            out.push_str("<w:ulTrailSpace/>");
        }
        if dop.do_not_expand_shift_return {
            out.push_str("<w:doNotExpandShiftReturn/>");
        }
        if dop.no_tab_hang_ind {
            out.push_str("<w:noTabHangInd/>");
        }
        out.push_str("</w:compat>");
    }
    out.push_str("</w:settings>");
    out
}

pub(super) fn write_rpr_xml(chp: &DocCharProps, fmt: &DocFormattingCatalog, out: &mut String) {
    let ascii = chp.ftc_ascii.and_then(|ftc| fmt.font_name(ftc));
    let h_ansi = chp.ftc_h_ansi.and_then(|ftc| fmt.font_name(ftc)).or(ascii);
    let east_asia = chp.ftc_east_asia.and_then(|ftc| fmt.font_name(ftc));
    let cs = chp.ftc_cs.and_then(|ftc| fmt.font_name(ftc));
    let has_props = ascii.is_some()
        || h_ansi.is_some()
        || east_asia.is_some()
        || cs.is_some()
        || chp.bold.is_some()
        || chp.bold_cs.is_some()
        || chp.italic.is_some()
        || chp.italic_cs.is_some()
        || chp.strike.is_some()
        || chp.dstrike.is_some()
        || chp.underline.is_some()
        || chp.size_hp.is_some()
        || chp.size_cs_hp.is_some()
        || chp.vert_align.is_some()
        || chp.color_hex.is_some()
        || chp.highlight.is_some()
        || chp.small_caps.is_some()
        || chp.all_caps.is_some()
        || chp.vanish.is_some()
        || chp.rtl.is_some();
    if !has_props {
        return;
    }
    let start_len = out.len();
    out.push_str("<w:rPr>");
    let inner_start = out.len();
    write_rfonts_xml(ascii, h_ansi, east_asia, cs, out);
    write_bool_rpr(out, "w:b", chp.bold);
    write_bool_rpr(out, "w:bCs", chp.bold_cs);
    write_bool_rpr(out, "w:i", chp.italic);
    write_bool_rpr(out, "w:iCs", chp.italic_cs);
    write_bool_rpr(out, "w:caps", chp.all_caps);
    write_bool_rpr(out, "w:smallCaps", chp.small_caps);
    write_bool_rpr(out, "w:strike", chp.strike);
    write_bool_rpr(out, "w:dstrike", chp.dstrike);
    write_bool_rpr(out, "w:vanish", chp.vanish);
    if let Some(hex) = &chp.color_hex {
        let _ = write!(out, r#"<w:color w:val="{hex}"/>"#);
    }
    if let Some(sz) = chp.size_hp.filter(|&s| s > 0) {
        let _ = write!(out, r#"<w:sz w:val="{sz}"/>"#);
    }
    if let Some(sz_cs) = chp.size_cs_hp.or(chp.size_hp).filter(|&s| s > 0) {
        let _ = write!(out, r#"<w:szCs w:val="{sz_cs}"/>"#);
    }
    if let Some(hl) = chp.highlight {
        let _ = write!(out, r#"<w:highlight w:val="{hl}"/>"#);
    }
    if let Some(kul) = chp.underline {
        let val = match kul {
            0 => "none",
            3 => "double",
            4 => "dotted",
            6 => "thick",
            7 => "dash",
            11 => "wave",
            _ => "single",
        };
        let _ = write!(out, r#"<w:u w:val="{val}"/>"#);
    }
    if let Some(iss) = chp.vert_align {
        match iss {
            1 => out.push_str(r#"<w:vertAlign w:val="superscript"/>"#),
            2 => out.push_str(r#"<w:vertAlign w:val="subscript"/>"#),
            _ => {}
        }
    }
    write_bool_rpr(out, "w:rtl", chp.rtl);
    if out.len() == inner_start {
        out.truncate(start_len);
        return;
    }
    out.push_str("</w:rPr>");
}

pub(super) fn write_bool_rpr(out: &mut String, tag: &str, val: Option<bool>) {
    match val {
        Some(true) => {
            let _ = write!(out, "<{tag}/>");
        }
        Some(false) => {
            let _ = write!(out, r#"<{tag} w:val="0"/>"#);
        }
        None => {}
    }
}

pub(super) fn write_drawing_run(rel_id: &str, cx: i64, cy: i64, pic_id: u32, out: &mut String) {
    let _ = write!(
        out,
        r#"<w:r><w:drawing><wp:inline xmlns:wp="{WP_NS}" distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/><wp:docPr id="{pic_id}" name="Picture {pic_id}"/><a:graphic xmlns:a="{DRAWINGML_NS}"><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic xmlns:pic="{PIC_NS}"><pic:nvPicPr><pic:cNvPr id="{pic_id}" name="Picture {pic_id}"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="{rel_id}" xmlns:r="{RELS_NS}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#
    );
}

pub(super) fn sanitize_xml_chars(input: &str, warnings: &mut WarningCollector) -> String {
    if is_valid_xml_text(input) {
        return input.to_owned();
    }
    warnings.push(ImportWarning {
        kind: ImportWarningKind::Repair,
        part: Some("word/document.xml".to_owned()),
        message: "stripped invalid XML control characters from binary DOC text".to_owned(),
    });
    input
        .chars()
        .filter(|&c| matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..='\u{10FFFF}'))
        .collect()
}

pub(super) fn ooxml_style_id_for(st: &crate::doc::sprm::DocStyleEntry) -> String {
    if (1..=9).contains(&st.sti) {
        return format!("Heading{}", st.sti);
    }
    if st.sti == 0 {
        return "Normal".to_owned();
    }
    let cleaned: String = st
        .name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    if cleaned.is_empty() {
        format!("DocStyle{}", st.istd)
    } else {
        cleaned
    }
}

pub(super) fn write_sect_pr_xml(
    sec: &DocSectionProps,
    header_rid: Option<&str>,
    footer_rid: Option<&str>,
    out: &mut String,
) {
    out.push_str("<w:sectPr>");
    if let Some(rid) = header_rid {
        let _ = write!(out, r#"<w:headerReference w:type="default" r:id="{rid}"/>"#);
    }
    if let Some(rid) = footer_rid {
        let _ = write!(out, r#"<w:footerReference w:type="default" r:id="{rid}"/>"#);
    }
    let sec_type = match sec.bkc {
        0 => Some("continuous"),
        1 => Some("nextColumn"),
        3 => Some("evenPage"),
        4 => Some("oddPage"),
        _ => None,
    };
    if let Some(t) = sec_type {
        let _ = write!(out, r#"<w:type w:val="{t}"/>"#);
    }
    let orient = if sec.landscape && sec.width_twips > sec.height_twips {
        r#" w:orient="landscape""#
    } else {
        ""
    };
    let _ = write!(
        out,
        r#"<w:pgSz w:w="{}" w:h="{}"{orient}/><w:pgMar w:top="{}" w:right="{}" w:bottom="{}" w:left="{}" w:header="{}" w:footer="{}" w:gutter="0"/>"#,
        sec.width_twips,
        sec.height_twips,
        sec.mar_top,
        sec.mar_right,
        sec.mar_bottom,
        sec.mar_left,
        sec.mar_header,
        sec.mar_footer
    );
    if sec.col_count > 1 || sec.col_sep {
        let sep = if sec.col_sep { r#" w:sep="1""# } else { "" };
        let _ = write!(
            out,
            r#"<w:cols w:num="{}" w:space="{}"{sep}/>"#,
            sec.col_count.max(1),
            sec.col_space
        );
    }
    if sec.bidi {
        out.push_str("<w:bidi/>");
    }
    out.push_str("</w:sectPr>");
}

pub(super) fn wrap_document_xml(
    body_inner: &str,
    sec: &DocSectionProps,
    header_rid: Option<&str>,
    footer_rid: Option<&str>,
) -> String {
    let mut sect_pr = String::new();
    write_sect_pr_xml(sec, header_rid, footer_rid, &mut sect_pr);
    format!(
        r#"{XML_HEADER}<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>{body_inner}{sect_pr}</w:body></w:document>"#
    )
}

pub(super) fn istd_has_cycle(
    start: u16,
    base_istd: u16,
    styles: &BTreeMap<u16, crate::doc::sprm::DocStyleEntry>,
) -> bool {
    let mut cur = Some(base_istd);
    for _ in 0..=styles.len().min(64) {
        let Some(id) = cur else {
            return false;
        };
        if id == start {
            return true;
        }
        cur = styles.get(&id).and_then(|s| s.based_on);
    }
    true
}

pub(super) fn build_style_id_map(
    styles: &BTreeMap<u16, crate::doc::sprm::DocStyleEntry>,
) -> BTreeMap<u16, String> {
    let mut id_by_istd: BTreeMap<u16, String> = BTreeMap::new();
    let mut seen_lower = BTreeSet::new();
    seen_lower.insert("normal".to_owned());
    if styles.contains_key(&0) {
        id_by_istd.insert(0, "Normal".to_owned());
    }
    for st in styles.values() {
        if !st.is_para || st.istd == 0 {
            continue;
        }
        let base = ooxml_style_id_for(st);
        let sid = if seen_lower.insert(base.to_ascii_lowercase()) {
            base
        } else {
            let mut candidate = format!("DocStyle{}", st.istd);
            if !seen_lower.insert(candidate.to_ascii_lowercase()) {
                let mut suffix = 1usize;
                loop {
                    candidate = format!("DocStyle{}_{suffix}", st.istd);
                    if seen_lower.insert(candidate.to_ascii_lowercase()) {
                        break;
                    }
                    suffix += 1;
                }
            }
            candidate
        };
        id_by_istd.insert(st.istd, sid);
    }
    id_by_istd
}

pub(super) fn build_styles_xml(
    fmt: &DocFormattingCatalog,
    warnings: &mut WarningCollector,
) -> Result<String, IoError> {
    let mut out = format!(r#"{XML_HEADER}<w:styles xmlns:w="{WML_NS}">"#);
    let d_ascii = fmt
        .default_fonts
        .ftc_ascii
        .and_then(|ftc| fmt.font_name(ftc));
    let d_h_ansi = fmt
        .default_fonts
        .ftc_h_ansi
        .and_then(|ftc| fmt.font_name(ftc))
        .or(d_ascii);
    let d_east_asia = fmt
        .default_fonts
        .ftc_east_asia
        .and_then(|ftc| fmt.font_name(ftc));
    let d_cs = fmt.default_fonts.ftc_cs.and_then(|ftc| fmt.font_name(ftc));
    if d_ascii.is_some() || d_h_ansi.is_some() || d_east_asia.is_some() || d_cs.is_some() {
        out.push_str("<w:docDefaults><w:rPrDefault><w:rPr>");
        write_rfonts_xml(d_ascii, d_h_ansi, d_east_asia, d_cs, &mut out);
        out.push_str("</w:rPr></w:rPrDefault></w:docDefaults>");
    }
    let mut id_by_istd = build_style_id_map(&fmt.styles);
    id_by_istd.entry(0).or_insert_with(|| "Normal".to_owned());

    out.push_str(
        r#"<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/>"#,
    );
    if let Some(normal) = fmt.styles.get(&0) {
        write_style_ppr_xml(normal, &fmt.styles, &mut out);
        write_rpr_xml(&normal.chp, fmt, &mut out);
    }
    out.push_str("</w:style>");

    for (&istd, sid) in &id_by_istd {
        if istd == 0 {
            continue;
        }
        let Some(st) = fmt.styles.get(&istd) else {
            continue;
        };
        let esc_id = escape_xml_attr(sid)?;
        let disp = if st.name.is_empty() {
            sid.clone()
        } else {
            st.name.clone()
        };
        let clean_disp = sanitize_xml_chars(&disp, warnings);
        let (raw_primary, raw_aliases) = match clean_disp.split_once(',') {
            Some((p, a)) => (p.trim(), Some(a.trim())),
            None => (clean_disp.as_str(), None),
        };
        let primary = if raw_primary.is_empty() {
            sid.as_str()
        } else {
            raw_primary
        };
        let esc_name = escape_xml_attr(primary)?;
        let _ = write!(
            out,
            r#"<w:style w:type="paragraph" w:styleId="{esc_id}"><w:name w:val="{esc_name}"/>"#
        );
        if let Some(aliases) = raw_aliases.filter(|a| !a.is_empty()) {
            let esc_aliases = escape_xml_attr(aliases)?;
            let _ = write!(out, r#"<w:aliases w:val="{esc_aliases}"/>"#);
        }
        if let Some(base_istd) = st.based_on
            && !istd_has_cycle(istd, base_istd, &fmt.styles)
            && let Some(base_sid) = id_by_istd.get(&base_istd)
        {
            let esc_base = escape_xml_attr(base_sid)?;
            let _ = write!(out, r#"<w:basedOn w:val="{esc_base}"/>"#);
        }
        write_style_ppr_xml(st, &fmt.styles, &mut out);
        write_rpr_xml(&st.chp, fmt, &mut out);
        out.push_str("</w:style>");
    }
    out.push_str("</w:styles>");
    Ok(out)
}

pub(super) fn build_numbering_xml(
    fmt: &DocFormattingCatalog,
    warnings: &mut WarningCollector,
) -> Result<Option<String>, IoError> {
    if fmt.lists.lists.is_empty() || fmt.lists.lfo_to_lsid.is_empty() {
        return Ok(None);
    }
    let mut out = format!(r#"{XML_HEADER}<w:numbering xmlns:w="{WML_NS}">"#);
    let mut lsid_to_abs = BTreeMap::new();
    for (idx, (&lsid, levels)) in fmt.lists.lists.iter().enumerate() {
        let abs_id = idx + 1;
        lsid_to_abs.insert(lsid, abs_id);
        let _ = write!(out, r#"<w:abstractNum w:abstractNumId="{abs_id}">"#);
        for (ilvl, lvl) in levels.iter().enumerate() {
            write_num_level(ilvl, lvl, &mut out, warnings)?;
        }
        out.push_str("</w:abstractNum>");
    }
    for (idx, lsid) in fmt.lists.lfo_to_lsid.iter().enumerate() {
        if let Some(&abs_id) = lsid_to_abs.get(lsid) {
            let num_id = idx + 1;
            let _ = write!(
                out,
                r#"<w:num w:numId="{num_id}"><w:abstractNumId w:val="{abs_id}"/></w:num>"#
            );
        }
    }
    out.push_str("</w:numbering>");
    Ok(Some(out))
}

pub(super) fn write_tabs_xml(stops: &[crate::doc::sprm::DocTabStop], out: &mut String) {
    if stops.is_empty() {
        return;
    }
    out.push_str("<w:tabs>");
    for stop in stops {
        let val = match stop.jc {
            1 => "center",
            2 => "right",
            3 => "decimal",
            4 => "bar",
            5 => "clear",
            6 => "num",
            _ => "left",
        };
        let leader = if stop.jc == 5 {
            None
        } else {
            match stop.leader {
                1 => Some("dot"),
                2 => Some("hyphen"),
                3 | 4 => Some("underscore"),
                5 => Some("middleDot"),
                _ => None,
            }
        };
        let _ = write!(out, r#"<w:tab w:val="{val}" w:pos="{}""#, stop.pos_twips);
        if let Some(l) = leader {
            let _ = write!(out, r#" w:leader="{l}""#);
        }
        out.push_str("/>");
    }
    out.push_str("</w:tabs>");
}

pub(super) fn write_ind_xml(pp: &DocParaProps, out: &mut String) {
    if pp.left_indent_twips.is_none()
        && pp.right_indent_twips.is_none()
        && pp.first_indent_twips.is_none()
    {
        return;
    }
    out.push_str("<w:ind");
    if let Some(l) = pp.left_indent_twips {
        let _ = write!(out, r#" w:left="{l}""#);
    }
    if let Some(r) = pp.right_indent_twips {
        let _ = write!(out, r#" w:right="{r}""#);
    }
    if let Some(f) = pp.first_indent_twips {
        if f >= 0 {
            let _ = write!(out, r#" w:firstLine="{f}""#);
        } else {
            let _ = write!(out, r#" w:hanging="{}""#, -f);
        }
    }
    out.push_str("/>");
}

pub(super) fn format_num_level_text(ilvl: usize, nfc: u8, raw: &str) -> String {
    if nfc == 23 {
        let mut out = String::with_capacity(raw.len().max(3));
        for ch in raw.chars() {
            let mapped = match ch {
                '\u{F0B7}' | '\u{00B7}' => '\u{2022}',
                '\u{F0A7}' => '\u{25AA}',
                '\u{F0A8}' => '\u{25C6}',
                '\u{F0D8}' => '\u{27A2}',
                '\u{F0FC}' => '\u{2713}',
                '\u{F000}'..='\u{F0FF}' => '\u{2022}',
                _ => ch,
            };
            out.push(mapped);
        }
        return if out.is_empty() {
            "\u{2022}".to_owned()
        } else {
            out
        };
    }
    if raw.is_empty() {
        return format!("%{}.", ilvl + 1);
    }
    let mut out = String::with_capacity(raw.len() + 2);
    for c in raw.chars() {
        let u = c as u32;
        if u < 9 {
            out.push('%');
            out.push(char::from_u32('1' as u32 + u).unwrap_or('1'));
        } else {
            out.push(c);
        }
    }
    out
}

pub(super) fn write_num_level(
    ilvl: usize,
    lvl: &DocListLevel,
    out: &mut String,
    warnings: &mut WarningCollector,
) -> Result<(), IoError> {
    let num_fmt = match lvl.nfc {
        0 => "decimal",
        1 => "upperRoman",
        2 => "lowerRoman",
        3 => "upperLetter",
        4 => "lowerLetter",
        5 => "ordinal",
        22 => "decimalZero",
        23 => "bullet",
        255 => "none",
        _ => "decimal",
    };
    let lvl_jc = match lvl.jc {
        1 => "center",
        2 => "right",
        _ => "left",
    };
    let suff_xml = match lvl.ixch_follow {
        1 => r#"<w:suff w:val="space"/>"#,
        2 => r#"<w:suff w:val="nothing"/>"#,
        _ => "",
    };
    let txt = format_num_level_text(ilvl, lvl.nfc, &lvl.text);
    let clean_txt = sanitize_xml_chars(&txt, warnings);
    let esc_txt = escape_xml_attr(&clean_txt)?;
    let _ = write!(
        out,
        r#"<w:lvl w:ilvl="{ilvl}"><w:start w:val="{}"/><w:numFmt w:val="{num_fmt}"/>{suff_xml}<w:lvlText w:val="{esc_txt}"/><w:lvlJc w:val="{lvl_jc}"/>"#,
        lvl.start_at.max(0),
    );
    let has_ppr = !lvl.pap.tab_stops.is_empty()
        || lvl.pap.left_indent_twips.is_some()
        || lvl.pap.right_indent_twips.is_some()
        || lvl.pap.first_indent_twips.is_some();
    if has_ppr {
        out.push_str("<w:pPr>");
        write_tabs_xml(&lvl.pap.tab_stops, out);
        write_ind_xml(&lvl.pap, out);
        out.push_str("</w:pPr>");
    }
    out.push_str("</w:lvl>");
    Ok(())
}

pub(super) fn build_core_xml(
    meta: &DocCoreMetadata,
    warnings: &mut WarningCollector,
) -> Result<Option<String>, IoError> {
    if meta.title.is_none()
        && meta.subject.is_none()
        && meta.author.is_none()
        && meta.keywords.is_none()
        && meta.comments.is_none()
    {
        return Ok(None);
    }
    let mut out = format!(
        r#"{XML_HEADER}<cp:coreProperties xmlns:cp="{CP_NS}" xmlns:dc="{DC_NS}" xmlns:xsi="{XSI_NS}">"#
    );
    write_core_field(&mut out, "dc:title", meta.title.as_deref(), warnings)?;
    write_core_field(&mut out, "dc:subject", meta.subject.as_deref(), warnings)?;
    write_core_field(&mut out, "dc:creator", meta.author.as_deref(), warnings)?;
    write_core_field(&mut out, "cp:keywords", meta.keywords.as_deref(), warnings)?;
    write_core_field(
        &mut out,
        "dc:description",
        meta.comments.as_deref(),
        warnings,
    )?;
    out.push_str("</cp:coreProperties>");
    Ok(Some(out))
}

pub(super) fn write_core_field(
    out: &mut String,
    tag: &str,
    val: Option<&str>,
    warnings: &mut WarningCollector,
) -> Result<(), IoError> {
    if let Some(v) = val {
        let clean = sanitize_xml_chars(v, warnings);
        let esc = escape_xml(&clean)?;
        let _ = write!(out, "<{tag}>{esc}</{tag}>");
    }
    Ok(())
}

pub(super) fn build_doc_rels_xml(
    rels: &[(String, String, String, bool)],
    warnings: &mut WarningCollector,
) -> Result<String, IoError> {
    let mut out = format!(r#"{XML_HEADER}<Relationships xmlns="{OPC_RELS_NS}">"#);
    for (id, ty, target, external) in rels {
        let clean_target = sanitize_xml_chars(target, warnings);
        let esc_t = escape_xml_attr(&clean_target)?;
        let mode = if *external {
            r#" TargetMode="External""#
        } else {
            ""
        };
        let _ = write!(
            out,
            r#"<Relationship Id="{id}" Type="{ty}" Target="{esc_t}"{mode}/>"#
        );
    }
    out.push_str("</Relationships>");
    Ok(out)
}

pub(super) fn build_root_rels_xml(has_core: bool) -> String {
    let mut out = format!(
        r#"{XML_HEADER}<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/>"#
    );
    if has_core {
        let _ = write!(
            out,
            r#"<Relationship Id="rId2" Type="{REL_TYPE_CORE_PROPERTIES}" Target="docProps/core.xml"/>"#
        );
    }
    out.push_str("</Relationships>");
    out
}

pub(super) fn build_content_types_xml(
    media_exts: &BTreeSet<(&'static str, &'static str)>,
    flags: ContentTypesFlags,
) -> String {
    let mut out = format!(
        r#"{XML_HEADER}<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="{CONTENT_TYPE_XML}"/>"#
    );
    for (ext, mime) in media_exts {
        let _ = write!(out, r#"<Default Extension="{ext}" ContentType="{mime}"/>"#);
    }
    let _ = write!(
        out,
        r#"<Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>"#
    );
    if flags.has_num {
        let _ = write!(
            out,
            r#"<Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/>"#
        );
    }
    if flags.has_ftn {
        let _ = write!(
            out,
            r#"<Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/>"#
        );
    }
    if flags.has_edn {
        let _ = write!(
            out,
            r#"<Override PartName="/word/endnotes.xml" ContentType="{CONTENT_TYPE_ENDNOTES}"/>"#
        );
    }
    if flags.has_cmt {
        let _ = write!(
            out,
            r#"<Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/>"#
        );
    }
    if flags.has_hdr {
        let _ = write!(
            out,
            r#"<Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/>"#
        );
    }
    if flags.has_ftr {
        let _ = write!(
            out,
            r#"<Override PartName="/word/footer1.xml" ContentType="{CONTENT_TYPE_FOOTER}"/>"#
        );
    }
    if flags.has_core {
        let _ = write!(
            out,
            r#"<Override PartName="/docProps/core.xml" ContentType="{CONTENT_TYPE_CORE_PROPERTIES}"/>"#
        );
    }
    out.push_str("</Types>");
    out
}
