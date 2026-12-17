use super::*;

pub(super) fn write_fontfaces_xml(
    xml: &mut String,
    font_faces: &BTreeMap<String, BTreeMap<u32, String>>,
) -> Result<(), IoError> {
    let _ = writeln!(xml, "    <hh:fontfaces itemCnt=\"{}\">", font_faces.len());
    for (lang, fonts) in font_faces {
        let escaped_lang = esc_attr(lang)?;
        let _ = writeln!(
            xml,
            "      <hh:fontface lang=\"{escaped_lang}\" fontCnt=\"{}\">",
            fonts.len()
        );
        for (id, face) in fonts {
            let escaped_face = esc_attr(face)?;
            let _ = writeln!(
                xml,
                "        <hh:font id=\"{id}\" face=\"{escaped_face}\" type=\"TTF\" isEmbedded=\"0\"/>"
            );
        }
        xml.push_str("      </hh:fontface>\n");
    }
    xml.push_str("    </hh:fontfaces>\n");
    Ok(())
}

pub(super) fn write_border_side_xml(
    xml: &mut String,
    tag: &str,
    side: &HwpxBorderSide,
) -> Result<(), IoError> {
    let line_type = esc_attr(&side.line_type)?;
    let width = esc_attr(&side.width_mm)?;
    let color = format_hwpx_color(side.color.as_deref());
    let _ = writeln!(
        xml,
        "        <hh:{tag} type=\"{line_type}\" width=\"{width}\" color=\"{color}\"/>"
    );
    Ok(())
}

pub(super) fn write_border_fills_xml(
    xml: &mut String,
    border_fills: &BTreeMap<u32, HwpxBorderFill>,
) -> Result<(), IoError> {
    let _ = writeln!(
        xml,
        "    <hh:borderFills itemCnt=\"{}\">",
        border_fills.len()
    );
    for bf in border_fills.values() {
        let _ = writeln!(
            xml,
            "      <hh:borderFill id=\"{}\" threeD=\"0\" shadow=\"0\" centerLine=\"NONE\" breakCellSeparateLine=\"0\">",
            bf.id
        );
        xml.push_str("        <hh:slash type=\"NONE\" Crooked=\"0\" isCounter=\"0\"/>\n");
        xml.push_str("        <hh:backSlash type=\"NONE\" Crooked=\"0\" isCounter=\"0\"/>\n");
        write_border_side_xml(xml, "leftBorder", &bf.left)?;
        write_border_side_xml(xml, "rightBorder", &bf.right)?;
        write_border_side_xml(xml, "topBorder", &bf.top)?;
        write_border_side_xml(xml, "bottomBorder", &bf.bottom)?;
        xml.push_str("        <hh:diagonal type=\"NONE\" width=\"0.1 mm\" color=\"none\"/>\n");
        if let Some(bg) = bf.bg_color.as_deref() {
            let face_color = format_hwpx_color(Some(bg));
            xml.push_str("        <hc:fillBrush>\n");
            let _ = writeln!(
                xml,
                "          <hc:winBrush faceColor=\"{face_color}\" hatchColor=\"#999999\" alpha=\"0\"/>"
            );
            xml.push_str("        </hc:fillBrush>\n");
        }
        xml.push_str("      </hh:borderFill>\n");
    }
    xml.push_str("    </hh:borderFills>\n");
    Ok(())
}

pub(super) fn write_char_props_xml(
    xml: &mut String,
    char_props: &BTreeMap<u32, HwpxCharPr>,
) -> Result<(), IoError> {
    let _ = writeln!(
        xml,
        "    <hh:charProperties itemCnt=\"{}\">",
        char_props.len()
    );
    for cp in char_props.values() {
        let text_color = format_hwpx_color(cp.text_color.as_deref());
        let shade_color = format_hwpx_color(cp.shade_color.as_deref());
        let ul_type = esc_attr(&cp.underline_type)?;
        let ul_color = format_hwpx_color(cp.underline_color.as_deref());
        let so_shape = esc_attr(&cp.strikeout_shape)?;
        let so_color = format_hwpx_color(cp.strikeout_color.as_deref());

        let _ = writeln!(
            xml,
            "      <hh:charPr id=\"{}\" height=\"{}\" textColor=\"{text_color}\" shadeColor=\"{shade_color}\" useFontSpace=\"0\" useKerning=\"0\" symMark=\"NONE\" borderFillIDRef=\"2\">",
            cp.id, cp.height_hu
        );
        let _ = writeln!(
            xml,
            "        <hh:fontRef hangul=\"{h}\" latin=\"{l}\" hanja=\"{h}\" japanese=\"{h}\" other=\"{h}\" symbol=\"{l}\" user=\"{h}\"/>",
            h = cp.font_ref_hangul,
            l = cp.font_ref_latin
        );
        let _ = writeln!(
            xml,
            "        <hh:ratio hangul=\"{r}\" latin=\"{r}\" hanja=\"{r}\" japanese=\"{r}\" other=\"{r}\" symbol=\"{r}\" user=\"{r}\"/>",
            r = cp.ratio_hangul
        );
        let _ = writeln!(
            xml,
            "        <hh:spacing hangul=\"{s}\" latin=\"{s}\" hanja=\"{s}\" japanese=\"{s}\" other=\"{s}\" symbol=\"{s}\" user=\"{s}\"/>",
            s = cp.spacing_hangul
        );
        xml.push_str("        <hh:relSz hangul=\"100\" latin=\"100\" hanja=\"100\" japanese=\"100\" other=\"100\" symbol=\"100\" user=\"100\"/>\n");
        xml.push_str("        <hh:offset hangul=\"0\" latin=\"0\" hanja=\"0\" japanese=\"0\" other=\"0\" symbol=\"0\" user=\"0\"/>\n");
        if cp.bold {
            xml.push_str("        <hh:bold/>\n");
        }
        if cp.italic {
            xml.push_str("        <hh:italic/>\n");
        }
        let _ = writeln!(
            xml,
            "        <hh:underline type=\"{ul_type}\" shape=\"SOLID\" color=\"{ul_color}\"/>"
        );
        let _ = writeln!(
            xml,
            "        <hh:strikeout shape=\"{so_shape}\" color=\"{so_color}\"/>"
        );
        if cp.superscript {
            xml.push_str("        <hh:supscript/>\n");
        }
        if cp.subscript {
            xml.push_str("        <hh:subscript/>\n");
        }
        xml.push_str("      </hh:charPr>\n");
    }
    xml.push_str("    </hh:charProperties>\n");
    Ok(())
}

pub(super) fn write_tab_props_xml(
    xml: &mut String,
    tab_props: &BTreeMap<u32, HwpxTabPr>,
) -> Result<(), IoError> {
    let _ = writeln!(
        xml,
        "    <hh:tabProperties itemCnt=\"{}\">",
        tab_props.len()
    );
    for tp in tab_props.values() {
        let _ = writeln!(
            xml,
            "      <hh:tabPr id=\"{}\" autoTabLeft=\"{}\" autoTabRight=\"{}\">",
            tp.id,
            bool_01(tp.auto_tab_left),
            bool_01(tp.auto_tab_right)
        );
        for item in &tp.items {
            let align = esc_attr(&item.align)?;
            let leader = esc_attr(&item.leader)?;
            let _ = writeln!(
                xml,
                "        <hh:tabItem pos=\"{}\" type=\"{align}\" leader=\"{leader}\" unit=\"HWPUNIT\"/>",
                item.pos_hu
            );
        }
        xml.push_str("      </hh:tabPr>\n");
    }
    xml.push_str("    </hh:tabProperties>\n");
    Ok(())
}

pub(super) fn write_numberings_xml(
    xml: &mut String,
    numberings: &BTreeMap<u32, HwpxNumbering>,
) -> Result<(), IoError> {
    let _ = writeln!(xml, "    <hh:numberings itemCnt=\"{}\">", numberings.len());
    for num in numberings.values() {
        let _ = writeln!(
            xml,
            "      <hh:numbering id=\"{}\" start=\"{}\">",
            num.id, num.start
        );
        for lvl in &num.levels {
            let align = esc_attr(&lvl.align)?;
            let num_format = esc_attr(&lvl.num_format)?;
            let text = esc_text(&lvl.text)?;
            let _ = writeln!(
                xml,
                "        <hh:paraHead start=\"{}\" level=\"{}\" align=\"{align}\" useInstWidth=\"1\" autoIndent=\"1\" widthAdjust=\"0\" textOffsetType=\"PERCENT\" textOffset=\"50\" numFormat=\"{num_format}\" charPrIDRef=\"4294967295\" checkable=\"0\">{text}</hh:paraHead>",
                lvl.start, lvl.level
            );
        }
        xml.push_str("      </hh:numbering>\n");
    }
    xml.push_str("    </hh:numberings>\n");
    Ok(())
}

pub(super) fn write_bullets_xml(
    xml: &mut String,
    bullets: &BTreeMap<u32, HwpxBullet>,
) -> Result<(), IoError> {
    let _ = writeln!(xml, "    <hh:bullets itemCnt=\"{}\">", bullets.len());
    for bul in bullets.values() {
        let char_attr = esc_attr(&bul.char_text)?;
        let level_text = esc_text(&bul.level_text)?;
        let _ = writeln!(
            xml,
            "      <hh:bullet id=\"{}\" char=\"{char_attr}\" useImage=\"0\">",
            bul.id
        );
        let _ = writeln!(
            xml,
            "        <hh:paraHead level=\"0\" align=\"LEFT\" useInstWidth=\"0\" autoIndent=\"1\" widthAdjust=\"0\" textOffsetType=\"PERCENT\" textOffset=\"50\" numFormat=\"DIGIT\" charPrIDRef=\"4294967295\" checkable=\"0\">{level_text}</hh:paraHead>"
        );
        xml.push_str("      </hh:bullet>\n");
    }
    xml.push_str("    </hh:bullets>\n");
    Ok(())
}

pub(super) fn write_para_props_xml(
    xml: &mut String,
    para_props: &BTreeMap<u32, HwpxParaPr>,
) -> Result<(), IoError> {
    let _ = writeln!(
        xml,
        "    <hh:paraProperties itemCnt=\"{}\">",
        para_props.len()
    );
    for pp in para_props.values() {
        let align = esc_attr(&pp.align)?;
        let heading_type = esc_attr(&pp.heading_type)?;
        let ls_type = esc_attr(&pp.line_spacing_type)?;

        let _ = writeln!(
            xml,
            "      <hh:paraPr id=\"{}\" tabPrIDRef=\"{}\" condense=\"0\" fontLineHeight=\"0\" snapToGrid=\"1\" suppressLineNumbers=\"0\" checked=\"0\">",
            pp.id, pp.tab_pr_id_ref
        );
        let _ = writeln!(
            xml,
            "        <hh:align horizontal=\"{align}\" vertical=\"BASELINE\"/>"
        );
        let _ = writeln!(
            xml,
            "        <hh:heading type=\"{heading_type}\" idRef=\"{}\" level=\"{}\"/>",
            pp.heading_id_ref, pp.heading_level
        );
        let _ = writeln!(
            xml,
            "        <hh:breakSetting breakLatinWord=\"KEEP_WORD\" breakNonLatinWord=\"KEEP_WORD\" widowOrphan=\"{}\" keepWithNext=\"{}\" keepLines=\"{}\" pageBreakBefore=\"{}\" lineWrap=\"BREAK\"/>",
            bool_01(pp.widow_orphan),
            bool_01(pp.keep_with_next),
            bool_01(pp.keep_lines),
            bool_01(pp.page_break_before)
        );
        xml.push_str("        <hh:autoSpacing eAsianEng=\"0\" eAsianNum=\"0\"/>\n");
        xml.push_str("        <hp:switch>\n");
        xml.push_str("          <hp:default>\n");
        xml.push_str("            <hh:margin>\n");
        let _ = writeln!(
            xml,
            "              <hc:intent value=\"{}\" unit=\"HWPUNIT\"/>",
            pp.indent_hu
        );
        let _ = writeln!(
            xml,
            "              <hc:left value=\"{}\" unit=\"HWPUNIT\"/>",
            pp.left_margin_hu
        );
        let _ = writeln!(
            xml,
            "              <hc:right value=\"{}\" unit=\"HWPUNIT\"/>",
            pp.right_margin_hu
        );
        let _ = writeln!(
            xml,
            "              <hc:prev value=\"{}\" unit=\"HWPUNIT\"/>",
            pp.prev_spacing_hu
        );
        let _ = writeln!(
            xml,
            "              <hc:next value=\"{}\" unit=\"HWPUNIT\"/>",
            pp.next_spacing_hu
        );
        xml.push_str("            </hh:margin>\n");
        let _ = writeln!(
            xml,
            "            <hh:lineSpacing type=\"{ls_type}\" value=\"{}\" unit=\"HWPUNIT\"/>",
            pp.line_spacing_value
        );
        xml.push_str("          </hp:default>\n");
        xml.push_str("        </hp:switch>\n");
        let _ = writeln!(
            xml,
            "        <hh:border borderFillIDRef=\"{}\" offsetLeft=\"0\" offsetRight=\"0\" offsetTop=\"0\" offsetBottom=\"0\" connect=\"0\" ignoreMargin=\"0\"/>",
            pp.border_fill_id_ref
        );
        xml.push_str("      </hh:paraPr>\n");
    }
    xml.push_str("    </hh:paraProperties>\n");
    Ok(())
}

pub(super) fn write_styles_xml(
    xml: &mut String,
    styles: &BTreeMap<u32, HwpxStyle>,
) -> Result<(), IoError> {
    let _ = writeln!(xml, "    <hh:styles itemCnt=\"{}\">", styles.len());
    for st in styles.values() {
        let style_type = esc_attr(&st.style_type)?;
        let name = esc_attr(&st.name)?;
        let eng_name = esc_attr(&st.eng_name)?;
        let _ = writeln!(
            xml,
            "      <hh:style id=\"{}\" type=\"{style_type}\" name=\"{name}\" engName=\"{eng_name}\" paraPrIDRef=\"{}\" charPrIDRef=\"{}\" nextStyleIDRef=\"{}\" langID=\"1042\" lockForm=\"0\"/>",
            st.id, st.para_pr_id_ref, st.char_pr_id_ref, st.next_style_id_ref
        );
    }
    xml.push_str("    </hh:styles>\n");
    Ok(())
}
