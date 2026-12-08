#![forbid(unsafe_code)]

use rocx_contracts::{EngineError, ResourceLimits};
use rocx_layout::{
    CompatibilityModeClass, CompatibilityProfile, CompatibilityRule, LayoutError, LineSpacingRule,
    NumberFormat, NumberingResolver, NumberingSuffix, ParagraphAlignment, RgbColor, SettingState,
    StyleCascade, TabStopAlignment, TableCellStyleContext, TableLookFlags, ThemeCatalog,
    UnderlineStyle, apply_theme_tint_shade,
};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
    CONTENT_TYPE_STYLES, CONTENT_TYPE_THEME, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlElement,
    OoxmlPackage, REL_TYPE_NUMBERING, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES,
    REL_TYPE_THEME, WML_NS, write_zip_deterministic,
};

fn find_wml_elements<'a>(elem: &'a OoxmlElement, local: &str, out: &mut Vec<&'a OoxmlElement>) {
    if elem.is_wml(local) {
        out.push(elem);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            find_wml_elements(ce, local, out);
        }
    }
}

fn build_pkg(
    doc_xml: &str,
    styles_xml: &str,
    settings_xml: &str,
    theme_xml: Option<&str>,
    numbering_xml: Option<&str>,
) -> OoxmlPackage {
    build_pkg_with_theme_path(
        doc_xml,
        styles_xml,
        settings_xml,
        theme_xml.map(|xml| ("word/theme/theme1.xml", "theme/theme1.xml", xml)),
        numbering_xml,
    )
}

fn build_pkg_with_theme_path(
    doc_xml: &str,
    styles_xml: &str,
    settings_xml: &str,
    theme: Option<(&str, &str, &str)>,
    numbering_xml: Option<&str>,
) -> OoxmlPackage {
    let mut ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>"#
    );
    let mut doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>"#
    );
    let mut extra_entries: Vec<(String, Vec<u8>)> = Vec::new();
    if let Some((part_path, rel_target, theme_xml)) = theme {
        ct.push_str(&format!(
            r#"<Override PartName="/{part_path}" ContentType="{CONTENT_TYPE_THEME}"/>"#
        ));
        doc_rels.push_str(&format!(
            r#"<Relationship Id="rId3" Type="{REL_TYPE_THEME}" Target="{rel_target}"/>"#
        ));
        extra_entries.push((part_path.to_owned(), theme_xml.as_bytes().to_vec()));
    }
    if let Some(numbering) = numbering_xml {
        ct.push_str(&format!(
            r#"<Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/>"#
        ));
        doc_rels.push_str(&format!(
            r#"<Relationship Id="rId4" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/>"#
        ));
        extra_entries.push((
            "word/numbering.xml".to_owned(),
            numbering.as_bytes().to_vec(),
        ));
    }
    ct.push_str("</Types>");
    doc_rels.push_str("</Relationships>");

    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );

    let mut entries: Vec<(String, Vec<u8>)> = vec![
        ("[Content_Types].xml".to_owned(), ct.into_bytes()),
        ("_rels/.rels".to_owned(), root_rels.into_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.into_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes().to_vec()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes().to_vec()),
        (
            "word/settings.xml".to_owned(),
            settings_xml.as_bytes().to_vec(),
        ),
    ];
    entries.extend(extra_entries);
    let borrowed: Vec<(String, &[u8])> = entries
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let zip = write_zip_deterministic(&borrowed).expect("zip");
    OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("open test docx")
        .0
}

#[test]
fn compat_profile_covers_modes_repeat_policies_and_rescues() {
    let word_uri = "http://schemas.microsoft.com/office/word";
    let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);

    // Mode 13 is Unlisted: no mode rule or mode-gated option applies, while explicit option flags apply.
    let s13 = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat>
            <w:noColumnBalance/>
            <w:splitPgBreakAndParaMark/>
            <w:noExtraLineSpacing/>
            <w:doNotUseHTMLParagraphAutoSpacing w:val="0"/>
            <w:doNotUseHTMLParagraphAutoSpacing w:val="1"/>
            <w:adjustLineHeightInTable w:val="custom"/>
            <w:doNotExpandShiftReturn/>
            <w:balanceSingleByteDoubleByteWidth/>
            <w:ulTrailSpace/>
            <w:compatSetting w:name="compatibilityMode" w:uri="{word_uri}" w:val="13"/>
        </w:compat></w:settings>"#
    );
    let pkg13 = build_pkg(&doc, &styles, &s13, None, None);
    let prof13 = CompatibilityProfile::from_package(&pkg13);
    assert_eq!(prof13.mode_value(), Some(13));
    assert_eq!(prof13.mode_class(), CompatibilityModeClass::Unlisted);
    assert!(!prof13.mode_refused());
    assert_eq!(prof13.open_type_features_state(), SettingState::Unset);
    assert!(!prof13.applies(CompatibilityRule::NoColumnBalance));
    assert!(!prof13.applies(CompatibilityRule::PageBreakMarkOnNextPage));
    assert!(!prof13.applies(CompatibilityRule::ContextualSpacingCollapse));
    assert!(!prof13.applies(CompatibilityRule::OptionalLigatures));
    assert!(!prof13.applies(CompatibilityRule::JustifiedSpaceShrink));
    assert!(!prof13.applies(CompatibilityRule::PageBreakLinesStretch));
    assert!(prof13.applies(CompatibilityRule::PreserveExactLineBaseline));
    assert!(prof13.applies(CompatibilityRule::AdjustLineHeightInTable));
    assert!(prof13.applies(CompatibilityRule::UnstretchedManualBreakLines));
    assert!(prof13.applies(CompatibilityRule::BalanceSingleByteDoubleByteWidth));
    assert!(prof13.applies(CompatibilityRule::UnderlineTrailingSpaces));
    // First occurrence wins for doNotUseHTMLParagraphAutoSpacing -> stays false.
    assert!(!prof13.applies(CompatibilityRule::FixedParagraphSpacing));

    // Duplicate mode declarations refuse the mode and fall back to Legacy.
    let dup_mode = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat>
            <w:compatSetting w:name="compatibilityMode" w:uri="{word_uri}" w:val="14"/>
            <w:compatSetting w:name="compatibilityMode" w:uri="{word_uri}" w:val="15"/>
        </w:compat></w:settings>"#
    );
    let pkg_dup = build_pkg(&doc, &styles, &dup_mode, None, None);
    let prof_dup = CompatibilityProfile::from_package(&pkg_dup);
    assert_eq!(prof_dup.mode_value(), None);
    assert!(prof_dup.mode_refused());
    assert_eq!(prof_dup.mode_class(), CompatibilityModeClass::Legacy);

    // Malformed mode inside compat rescued by valid direct compatSetting under settings.
    let rescued = format!(
        r#"<w:settings xmlns:w="{WML_NS}">
            <w:compat><w:compatSetting w:name="compatibilityMode" w:uri="{word_uri}" w:val="abc"/></w:compat>
            <w:compatSetting w:name="compatibilityMode" w:uri="{word_uri}" w:val="16"/>
        </w:settings>"#
    );
    let pkg_rescued = build_pkg(&doc, &styles, &rescued, None, None);
    let prof_rescued = CompatibilityProfile::from_package(&pkg_rescued);
    assert_eq!(prof_rescued.mode_value(), Some(16));
    assert!(!prof_rescued.mode_refused());
    assert_eq!(prof_rescued.mode_class(), CompatibilityModeClass::Modern);
    assert!(prof_rescued.applies(CompatibilityRule::JustifiedSpaceShrink));
    assert!(prof_rescued.applies(CompatibilityRule::ContextualSpacingCollapse));
}

#[test]
fn theme_resolves_custom_path_clr_scheme_mapping_and_font_lang() {
    let a_ns = rocx_store::DRAWINGML_NS;
    let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}">
            <w:clrSchemeMapping w:bg1="dark1" w:t1="light1" w:bg2="dark2" w:t2="light2" w:accent1="accent1"/>
            <w:themeFontLang w:val="en-US" w:eastAsia="ja-JP" w:bidi="ar-SA"/>
        </w:settings>"#
    );
    let theme_xml = format!(
        r#"<a:theme xmlns:a="{a_ns}" name="Custom">
            <a:themeElements>
                <a:clrScheme name="Custom">
                    <a:dk1><a:srgbClr val="111111"/></a:dk1>
                    <a:lt1><a:srgbClr val="EEEEEE"/></a:lt1>
                    <a:dk2><a:srgbClr val="222222"/></a:dk2>
                    <a:lt2><a:srgbClr val="DDDDDD"/></a:lt2>
                    <a:accent1><a:srgbClr val="FF0000"/></a:accent1>
                </a:clrScheme>
                <a:fontScheme name="Custom">
                    <a:majorFont>
                        <a:latin typeface="Aptos Display"/>
                        <a:ea typeface=""/>
                        <a:cs typeface=""/>
                        <a:font script="Jpan" typeface="Yu Gothic Light"/>
                        <a:font script="Arab" typeface="Arial"/>
                    </a:majorFont>
                    <a:minorFont>
                        <a:latin typeface="Aptos"/>
                        <a:ea typeface=""/>
                        <a:cs typeface=""/>
                        <a:font script="Jpan" typeface="Yu Mincho"/>
                    </a:minorFont>
                </a:fontScheme>
            </a:themeElements>
        </a:theme>"#
    );
    let pkg = build_pkg_with_theme_path(
        &doc,
        &styles,
        &settings,
        Some((
            "word/theme/customTheme.xml",
            "theme/customTheme.xml",
            &theme_xml,
        )),
        None,
    );
    let theme = ThemeCatalog::from_package(&pkg);
    assert_eq!(
        theme.resolve_color("bg1"),
        Some(RgbColor::new(0x11, 0x11, 0x11))
    );
    assert_eq!(
        theme.resolve_color("tx1"),
        Some(RgbColor::new(0xEE, 0xEE, 0xEE))
    );
    assert_eq!(theme.resolve_font("+mj-ea"), Some("Yu Gothic Light"));
    assert_eq!(theme.resolve_font("+mn-ea"), Some("Yu Mincho"));
    assert_eq!(theme.resolve_font("+mj-cs"), Some("Arial"));

    // Primary red #FF0000 at 50% shade -> #800000, invalid hex returns base unchanged.
    let red = RgbColor::new(0xFF, 0x00, 0x00);
    assert_eq!(
        apply_theme_tint_shade(red, None, Some("80")),
        RgbColor::new(0x80, 0x00, 0x00)
    );
    assert_eq!(apply_theme_tint_shade(red, Some("ZZ"), None), red);
}

#[test]
fn style_cascade_handles_toggles_cycles_borders_tabs_and_tbl_look() {
    let a_ns = rocx_store::DRAWINGML_NS;
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p>
                <w:pPr>
                    <w:pStyle w:val="Boxed"/>
                    <w:tabs><w:tab w:val="clear" w:pos="720"/><w:tab w:val="right" w:pos="2880" w:leader="dot"/></w:tabs>
                    <w:pBdr><w:bottom w:val="none"/></w:pBdr>
                    <w:rPr><w:sz w:val="16"/></w:rPr>
                </w:pPr>
                <w:r><w:rPr><w:rStyle w:val="NotBold"/><w:color w:val="000000" w:themeColor="accent1" w:themeTint="33"/><w:u w:val="single" w:color="FF0000"/></w:rPr><w:t>Hello</w:t></w:r>
            </w:p>
        </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:docDefaults>
                <w:rPrDefault><w:rPr><w:b/><w:rFonts w:asciiTheme="minorHAnsi"/></w:rPr></w:rPrDefault>
            </w:docDefaults>
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
                <w:rPr><w:b/></w:rPr>
            </w:style>
            <w:style w:type="paragraph" w:styleId="Boxed">
                <w:name w:val="Boxed"/>
                <w:basedOn w:val="Normal"/>
                <w:pPr>
                    <w:tabs><w:tab w:val="left" w:pos="720"/></w:tabs>
                    <w:pBdr><w:top w:val="single" w:sz="8" w:space="4" w:color="112233"/><w:bottom w:val="single" w:sz="8"/></w:pBdr>
                </w:pPr>
                <w:rPr><w:b/></w:rPr>
            </w:style>
            <w:style w:type="paragraph" w:styleId="CycleA"><w:basedOn w:val="CycleB"/><w:pPr><w:jc w:val="right"/></w:pPr></w:style>
            <w:style w:type="paragraph" w:styleId="CycleB"><w:basedOn w:val="CycleA"/></w:style>
            <w:style w:type="character" w:styleId="NotBold">
                <w:name w:val="Not Bold"/>
                <w:rPr><w:b w:val="0"/></w:rPr>
            </w:style>
            <w:style w:type="table" w:styleId="GridBands">
                <w:name w:val="Grid Bands"/>
                <w:tblStylePr w:type="firstRow"><w:rPr><w:i/></w:rPr><w:pPr><w:jc w:val="center"/></w:pPr></w:tblStylePr>
                <w:tblStylePr w:type="band1Horz"><w:rPr><w:caps/></w:rPr></w:tblStylePr>
            </w:style>
        </w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let theme_xml = format!(
        r#"<a:theme xmlns:a="{a_ns}"><a:themeElements>
            <a:clrScheme name="Office"><a:accent1><a:srgbClr val="4472C4"/></a:accent1></a:clrScheme>
            <a:fontScheme name="Office"><a:majorFont><a:latin typeface="Calibri Light"/></a:majorFont><a:minorFont><a:latin typeface="Calibri"/></a:minorFont></a:fontScheme>
        </a:themeElements></a:theme>"#
    );
    let pkg = build_pkg(&doc, &styles, &settings, Some(&theme_xml), None);
    let compat = CompatibilityProfile::from_package(&pkg);
    let theme = ThemeCatalog::from_package(&pkg);
    let cascade = StyleCascade::from_package(&pkg, &theme, &compat);

    let mut p_elems = Vec::new();
    let mut p_pr_elems = Vec::new();
    let mut r_pr_elems = Vec::new();
    find_wml_elements(&pkg.main_part().root, "p", &mut p_elems);
    find_wml_elements(&pkg.main_part().root, "pPr", &mut p_pr_elems);
    find_wml_elements(&pkg.main_part().root, "rPr", &mut r_pr_elems);
    assert_eq!(p_elems.len(), 1);

    let resolved_p = cascade.resolve_paragraph(None, p_pr_elems.first().copied(), None);
    // docDefaults <w:b/> short-circuits through Normal and Boxed, and mark size 8pt stays on mark only.
    assert!(resolved_p.default_run_style.is_bold());
    assert!((resolved_p.default_run_style.font_size_pt - 10.0).abs() < 1e-3);
    assert!((resolved_p.mark_run_style().font_size_pt - 8.0).abs() < 1e-3);
    assert_eq!(
        resolved_p.default_run_style.font_family.as_deref(),
        Some("Calibri")
    );

    // Tab 720 cleared; tab 2880 right dot remains.
    assert_eq!(resolved_p.tab_stops.len(), 1);
    assert!((resolved_p.tab_stops[0].position_pt - 144.0).abs() < 1e-6);

    // Border top inherited from Boxed; bottom cleared by w:val="none".
    let borders = resolved_p.borders.as_ref().expect("borders present");
    assert!(borders.top.is_some());
    assert!(borders.bottom.is_none());

    // Run inside Boxed paragraph with NotBold character style clears docDefaults <w:b/>,
    // resolves accent1+themeTint="33" to #DAE3F3, and sets single red underline.
    let run_r_pr = r_pr_elems.last().copied();
    let resolved_r = cascade.resolve_run(&resolved_p.default_run_style, None, run_r_pr);
    assert!(!resolved_r.is_bold());
    assert_eq!(resolved_r.color, Some(RgbColor::new(0xDA, 0xE3, 0xF3)));
    assert_eq!(resolved_r.underline, UnderlineStyle::Single);
    assert_eq!(
        resolved_r.underline_color(),
        Some(RgbColor::new(0xFF, 0x00, 0x00))
    );

    // Cyclic basedOn chain terminates cleanly.
    let cyclic = cascade.resolve_paragraph(Some("CycleA"), None, None);
    assert_eq!(cyclic.alignment, ParagraphAlignment::Right);

    // Table conditional regions masked by TableLookFlags.
    let look = TableLookFlags {
        first_row: true,
        no_h_band: false,
        ..Default::default()
    };
    let row0 = cascade.resolve_paragraph(
        None,
        None,
        Some(&TableCellStyleContext {
            table_style_id: Some("GridBands"),
            tbl_look: look,
            row_index: 0,
            row_count: 3,
            col_index: 0,
            col_count: 2,
        }),
    );
    assert!(row0.default_run_style.is_italic());
    assert!(!row0.default_run_style.is_caps());
    assert_eq!(row0.alignment, ParagraphAlignment::Center);

    let row1 = cascade.resolve_paragraph(
        None,
        None,
        Some(&TableCellStyleContext {
            table_style_id: Some("GridBands"),
            tbl_look: look,
            row_index: 1,
            row_count: 3,
            col_index: 0,
            col_count: 2,
        }),
    );
    assert!(row1.default_run_style.is_caps());
    assert!(!row1.default_run_style.is_italic());
}

#[test]
fn numbering_formats_symbol_bullets_is_lgl_and_num_style_link() {
    assert_eq!(NumberFormat::UpperRoman.format_value(14), "XIV");
    assert_eq!(NumberFormat::LowerLetter.format_value(27), "aa");
    assert_eq!(NumberFormat::Ordinal.format_value(21), "21st");
    assert_eq!(NumberFormat::CardinalText.format_value(23), "Twenty-three");
    assert_eq!(NumberFormat::OrdinalText.format_value(23), "Twenty-third");
    assert_eq!(NumberFormat::Chicago.format_value(5), "**");
    assert_eq!(NumberFormat::NumberInDash.format_value(3), "- 3 -");

    let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:style w:type="paragraph" w:styleId="LinkedListStyle">
                <w:pPr><w:numPr><w:numId w:val="2"/></w:numPr></w:pPr>
            </w:style>
        </w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let numbering = format!(
        r#"<w:numbering xmlns:w="{WML_NS}">
            <w:abstractNum w:abstractNumId="1">
                <w:numStyleLink w:val="LinkedListStyle"/>
            </w:abstractNum>
            <w:abstractNum w:abstractNumId="2">
                <w:lvl w:ilvl="0">
                    <w:numFmt w:val="upperRoman"/>
                    <w:lvlText w:val="%1"/>
                </w:lvl>
                <w:lvl w:ilvl="1">
                    <w:numFmt w:val="lowerLetter"/>
                    <w:lvlText w:val="Art. %1.%2"/>
                    <w:isLgl/>
                    <w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr>
                </w:lvl>
                <w:lvl w:ilvl="2">
                    <w:numFmt w:val="bullet"/>
                    <w:lvlText w:val="&#xF0B7;"/>
                    <w:rPr><w:rFonts w:ascii="Symbol" w:hAnsi="Symbol"/></w:rPr>
                </w:lvl>
            </w:abstractNum>
            <w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>
            <w:num w:numId="2"><w:abstractNumId w:val="2"/></w:num>
        </w:numbering>"#
    );
    let pkg = build_pkg(&doc, &styles, &settings, None, Some(&numbering));
    let compat = CompatibilityProfile::from_package(&pkg);
    let theme = ThemeCatalog::from_package(&pkg);
    let cascade = StyleCascade::from_package(&pkg, &theme, &compat);
    let mut resolver = NumberingResolver::from_package(&pkg, &compat, &cascade);

    // numId=0 returns None.
    assert!(resolver.advance("0", 0).is_none());

    // numId=1 delegates via numStyleLink -> LinkedListStyle -> numId=2 -> abstractNumId=2.
    let item0 = resolver.advance("1", 0).expect("numStyleLink level 0");
    assert_eq!(item0.marker_text, "I");
    assert_eq!(item0.abstract_num_id, "2");

    // isLgl renders both %1 and %2 in decimal!
    let item1 = resolver.advance("1", 1).expect("isLgl level 1");
    assert_eq!(item1.marker_text, "Art. 1.1");
    assert_eq!(item1.suffix, NumberingSuffix::Tab);
    assert!(item1.uses_indent_tab_stop);
    assert_eq!(item1.numbering_tab_stop_pt, Some(36.0));

    // Symbol font PUA bullet maps to '•'.
    let bullet = resolver.advance("2", 2).expect("symbol bullet");
    assert_eq!(bullet.marker_text, "•");

    // LayoutError -> EngineError conversion works cleanly.
    let err = EngineError::from(LayoutError::ResourceLimitExceeded("pages".to_owned()));
    assert!(matches!(err, EngineError::ResourceLimitExceeded(_)));
}

#[test]
fn spacing_defers_line_twips_conversion_and_honors_fixed_paragraph_spacing() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:pPr><w:pStyle w:val="BaseExact"/><w:spacing w:lineRule="auto"/></w:pPr></w:p>
            <w:p><w:pPr><w:spacing w:before="120" w:after="200" w:beforeAutospacing="1" w:afterAutospacing="1"/></w:pPr></w:p>
        </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:style w:type="paragraph" w:styleId="BaseAuto">
                <w:pPr><w:spacing w:line="259" w:lineRule="auto"/></w:pPr>
            </w:style>
            <w:style w:type="paragraph" w:styleId="DerivedExact">
                <w:basedOn w:val="BaseAuto"/>
                <w:pPr><w:spacing w:lineRule="exact"/></w:pPr>
            </w:style>
            <w:style w:type="paragraph" w:styleId="BaseExact">
                <w:pPr><w:spacing w:line="240" w:lineRule="exact"/></w:pPr>
            </w:style>
        </w:styles>"#
    );
    let settings_fixed = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:doNotUseHTMLParagraphAutoSpacing/></w:compat></w:settings>"#
    );
    let pkg_fixed = build_pkg(&doc, &styles, &settings_fixed, None, None);
    let compat_fixed = CompatibilityProfile::from_package(&pkg_fixed);
    let theme_fixed = ThemeCatalog::from_package(&pkg_fixed);
    let cascade_fixed = StyleCascade::from_package(&pkg_fixed, &theme_fixed, &compat_fixed);

    let derived = cascade_fixed.resolve_paragraph(Some("DerivedExact"), None, None);
    assert_eq!(derived.line_spacing.rule, LineSpacingRule::Exact);
    assert!((derived.line_spacing.value - 12.95).abs() < 1e-6);

    let mut p_pr_elems = Vec::new();
    find_wml_elements(&pkg_fixed.main_part().root, "pPr", &mut p_pr_elems);
    let exact_to_auto = cascade_fixed.resolve_paragraph(None, Some(p_pr_elems[0]), None);
    assert_eq!(exact_to_auto.line_spacing.rule, LineSpacingRule::Auto);
    assert!((exact_to_auto.line_spacing.value - 240.0).abs() < 1e-6);

    let fixed_auto = cascade_fixed.resolve_paragraph(None, Some(p_pr_elems[1]), None);
    assert!((fixed_auto.space_before_pt - 6.0).abs() < 1e-6);
    assert!((fixed_auto.space_after_pt - 10.0).abs() < 1e-6);

    let settings_html = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg_html = build_pkg(&doc, &styles, &settings_html, None, None);
    let compat_html = CompatibilityProfile::from_package(&pkg_html);
    let cascade_html = StyleCascade::from_package(&pkg_html, &theme_fixed, &compat_html);
    let mut html_p_pr = Vec::new();
    find_wml_elements(&pkg_html.main_part().root, "pPr", &mut html_p_pr);
    let auto_applied = cascade_html.resolve_paragraph(None, Some(html_p_pr[1]), None);
    assert!((auto_applied.space_before_pt - 14.0).abs() < 1e-6);
    assert!((auto_applied.space_after_pt - 14.0).abs() < 1e-6);
}

#[test]
fn cascade_cache_token_tracks_all_cascade_inputs() {
    let word_uri = "http://schemas.microsoft.com/office/word";
    let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let base_styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:docDefaults>
                <w:pPrDefault><w:pPr><w:spacing w:after="120"/><w:pBdr><w:top w:val="single" w:sz="4"/></w:pBdr><w:tabs><w:tab w:val="left" w:pos="720"/></w:tabs></w:pPr></w:pPrDefault>
                <w:rPrDefault><w:rPr><w:sz w:val="22"/></w:rPr></w:rPrDefault>
            </w:docDefaults>
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
            <w:style w:type="paragraph" w:styleId="NormalAlt"><w:name w:val="Normal Alt"/></w:style>
            <w:style w:type="paragraph" w:styleId="Child">
                <w:basedOn w:val="Normal"/>
                <w:pPr><w:pBdr><w:bottom w:val="single" w:sz="4"/></w:pBdr><w:tabs><w:tab w:val="right" w:pos="1440"/></w:tabs><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr>
            </w:style>
            <w:style w:type="character" w:default="1" w:styleId="DefaultChar"><w:name w:val="Default Char"/></w:style>
            <w:style w:type="table" w:default="1" w:styleId="DefaultTable"><w:name w:val="Default Table"/></w:style>
        </w:styles>"#
    );
    let base_settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="{word_uri}" w:val="15"/></w:compat></w:settings>"#
    );
    let token_for = |styles_xml: &str, settings_xml: &str| {
        let pkg = build_pkg(&doc, styles_xml, settings_xml, None, None);
        let compat = CompatibilityProfile::from_package(&pkg);
        let theme = ThemeCatalog::from_package(&pkg);
        StyleCascade::from_package(&pkg, &theme, &compat).cache_token()
    };

    let base_tok = token_for(&base_styles, &base_settings);
    let cases = [
        (
            "docDefaults pPr",
            base_styles.replace(r#"w:after="120""#, r#"w:after="160""#),
            base_settings.clone(),
        ),
        (
            "docDefaults pBdr",
            base_styles.replace(
                r#"<w:pBdr><w:top w:val="single" w:sz="4"/></w:pBdr>"#,
                r#"<w:pBdr><w:top w:val="single" w:sz="8"/></w:pBdr>"#,
            ),
            base_settings.clone(),
        ),
        (
            "docDefaults tabs",
            base_styles.replace(
                r#"<w:tabs><w:tab w:val="left" w:pos="720"/></w:tabs>"#,
                r#"<w:tabs><w:tab w:val="left" w:pos="1080"/></w:tabs>"#,
            ),
            base_settings.clone(),
        ),
        (
            "docDefaults rPr",
            base_styles.replace(r#"<w:sz w:val="22"/>"#, r#"<w:sz w:val="24"/>"#),
            base_settings.clone(),
        ),
        (
            "style basedOn",
            base_styles.replace(
                r#"<w:basedOn w:val="Normal"/>"#,
                r#"<w:basedOn w:val="NormalAlt"/>"#,
            ),
            base_settings.clone(),
        ),
        (
            "style pBdr",
            base_styles.replace(
                r#"<w:pBdr><w:bottom w:val="single" w:sz="4"/></w:pBdr>"#,
                r#"<w:pBdr><w:bottom w:val="double" w:sz="4"/></w:pBdr>"#,
            ),
            base_settings.clone(),
        ),
        (
            "style tabs",
            base_styles.replace(
                r#"<w:tabs><w:tab w:val="right" w:pos="1440"/></w:tabs>"#,
                r#"<w:tabs><w:tab w:val="right" w:pos="2880"/></w:tabs>"#,
            ),
            base_settings.clone(),
        ),
        (
            "style numPr",
            base_styles.replace(r#"<w:numId w:val="1"/>"#, r#"<w:numId w:val="2"/>"#),
            base_settings.clone(),
        ),
        (
            "default style id",
            base_styles.replace(
                r#"<w:style w:type="character" w:default="1" w:styleId="DefaultChar">"#,
                r#"<w:style w:type="character" w:styleId="DefaultChar">"#,
            ),
            base_settings.clone(),
        ),
        (
            "ContextualSpacingCollapse compat rule",
            base_styles.clone(),
            base_settings.replace(r#"w:val="15""#, r#"w:val="13""#),
        ),
    ];

    for (label, s_xml, st_xml) in cases {
        assert_ne!(
            token_for(&s_xml, &st_xml),
            base_tok,
            "cache_token did not change when modifying {label}"
        );
    }
}

#[test]
fn run_lane_restoration_preserves_east_asia_and_direct_pbdr_resolves_theme() {
    let a_ns = rocx_store::DRAWINGML_NS;
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p>
                <w:pPr>
                    <w:pStyle w:val="BidiPara"/>
                    <w:pBdr>
                        <w:top w:val="single" w:sz="8" w:color="000000" w:themeColor="accent1" w:themeTint="33" w:frame="1"/>
                        <w:bottom w:val="single" w:sz="8" w:color="000000" w:themeColor="accent1" w:themeShade="BF"/>
                    </w:pBdr>
                </w:pPr>
                <w:r><w:rPr><w:rtl w:val="0"/></w:rPr><w:t>Latin</w:t></w:r>
                <w:r><w:rPr><w:cs w:val="0"/></w:rPr><w:t>Latin2</w:t></w:r>
            </w:p>
        </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:style w:type="paragraph" w:styleId="BidiPara">
                <w:rPr>
                    <w:rFonts w:ascii="Calibri" w:eastAsia="MS Mincho" w:cs="Arial"/>
                    <w:rtl/>
                </w:rPr>
            </w:style>
            <w:style w:type="paragraph" w:styleId="CsPara">
                <w:rPr>
                    <w:rFonts w:ascii="Calibri" w:eastAsia="MS Gothic" w:cs="Arial"/>
                    <w:cs/>
                </w:rPr>
            </w:style>
        </w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let theme_xml = format!(
        r#"<a:theme xmlns:a="{a_ns}"><a:themeElements>
            <a:clrScheme name="Office"><a:accent1><a:srgbClr val="4472C4"/></a:accent1></a:clrScheme>
            <a:fontScheme name="Office"><a:majorFont><a:latin typeface="Calibri Light"/></a:majorFont><a:minorFont><a:latin typeface="Calibri"/></a:minorFont></a:fontScheme>
        </a:themeElements></a:theme>"#
    );
    let pkg = build_pkg(&doc, &styles, &settings, Some(&theme_xml), None);
    let compat = CompatibilityProfile::from_package(&pkg);
    let theme = ThemeCatalog::from_package(&pkg);
    let cascade = StyleCascade::from_package(&pkg, &theme, &compat);

    let mut p_pr_elems = Vec::new();
    let mut r_pr_elems = Vec::new();
    find_wml_elements(&pkg.main_part().root, "pPr", &mut p_pr_elems);
    find_wml_elements(&pkg.main_part().root, "rPr", &mut r_pr_elems);

    let resolved_p = cascade.resolve_paragraph(None, p_pr_elems.first().copied(), None);
    assert_eq!(
        resolved_p.default_run_style.font_family.as_deref(),
        Some("Arial")
    );
    assert_eq!(
        resolved_p
            .default_run_style
            .font_family_east_asia
            .as_deref(),
        Some("Arial")
    );
    let borders = resolved_p.borders.as_ref().expect("direct pBdr present");
    assert_eq!(
        borders.top.as_ref().and_then(|e| e.color),
        Some(RgbColor::new(0xDA, 0xE3, 0xF3))
    );
    assert_eq!(
        borders.bottom.as_ref().and_then(|e| e.color),
        Some(RgbColor::new(0x2F, 0x54, 0x96))
    );

    let restored_rtl =
        cascade.resolve_run(&resolved_p.default_run_style, None, Some(r_pr_elems[0]));
    assert_eq!(restored_rtl.font_family.as_deref(), Some("Calibri"));
    assert_eq!(
        restored_rtl.font_family_east_asia.as_deref(),
        Some("MS Mincho")
    );

    let cs_para = cascade.resolve_paragraph(Some("CsPara"), None, None);
    let restored_cs = cascade.resolve_run(&cs_para.default_run_style, None, Some(r_pr_elems[1]));
    assert_eq!(restored_cs.font_family.as_deref(), Some("Calibri"));
    assert_eq!(
        restored_cs.font_family_east_asia.as_deref(),
        Some("MS Gothic")
    );
}

#[test]
fn numbering_start_override_num_tabs_and_non_hanging_indents() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:pPr><w:tabs><w:tab w:val="num" w:pos="540"/></w:tabs></w:pPr></w:p></w:body></w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let numbering = format!(
        r#"<w:numbering xmlns:w="{WML_NS}">
            <w:abstractNum w:abstractNumId="1">
                <w:lvl w:ilvl="0">
                    <w:start w:val="1"/>
                    <w:numFmt w:val="decimal"/>
                    <w:lvlText w:val="%1."/>
                    <w:suff w:val="tab"/>
                    <w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr>
                </w:lvl>
                <w:lvl w:ilvl="1">
                    <w:start w:val="1"/>
                    <w:numFmt w:val="decimal"/>
                    <w:lvlText w:val="%2."/>
                    <w:suff w:val="tab"/>
                    <w:pPr><w:tabs><w:tab w:val="num" w:pos="540"/></w:tabs><w:ind w:left="720" w:hanging="360"/></w:pPr>
                </w:lvl>
                <w:lvl w:ilvl="2">
                    <w:start w:val="1"/>
                    <w:numFmt w:val="decimal"/>
                    <w:lvlText w:val="%3."/>
                    <w:suff w:val="tab"/>
                    <w:pPr><w:tabs><w:tab w:val="num" w:pos="1440"/></w:tabs><w:ind w:left="720" w:hanging="360"/></w:pPr>
                </w:lvl>
                <w:lvl w:ilvl="3">
                    <w:start w:val="1"/>
                    <w:numFmt w:val="decimal"/>
                    <w:lvlText w:val="%4."/>
                    <w:suff w:val="tab"/>
                    <w:pPr><w:ind w:left="720" w:firstLine="360"/></w:pPr>
                </w:lvl>
                <w:lvl w:ilvl="4">
                    <w:start w:val="1"/>
                    <w:numFmt w:val="decimal"/>
                    <w:lvlText w:val="%5."/>
                    <w:suff w:val="tab"/>
                    <w:pPr><w:tabs><w:tab w:val="num" w:pos="1080"/></w:tabs><w:ind w:left="720"/></w:pPr>
                </w:lvl>
            </w:abstractNum>
            <w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>
            <w:num w:numId="2">
                <w:abstractNumId w:val="1"/>
                <w:lvlOverride w:ilvl="0">
                    <w:startOverride w:val="5"/>
                    <w:lvl w:ilvl="0">
                        <w:numFmt w:val="decimal"/>
                        <w:lvlText w:val="(%1)"/>
                    </w:lvl>
                </w:lvlOverride>
            </w:num>
            <w:num w:numId="3">
                <w:abstractNumId w:val="1"/>
                <w:lvlOverride w:ilvl="0">
                    <w:startOverride w:val="5"/>
                    <w:lvl w:ilvl="0">
                        <w:start w:val="9"/>
                        <w:numFmt w:val="decimal"/>
                        <w:lvlText w:val="[%1]"/>
                    </w:lvl>
                </w:lvlOverride>
            </w:num>
        </w:numbering>"#
    );
    let pkg = build_pkg(&doc, &styles, &settings, None, Some(&numbering));
    let compat = CompatibilityProfile::from_package(&pkg);
    let theme = ThemeCatalog::from_package(&pkg);
    let cascade = StyleCascade::from_package(&pkg, &theme, &compat);
    let mut resolver = NumberingResolver::from_package(&pkg, &compat, &cascade);

    // Direct paragraph tab stop with w:val="num" parses into TabStopAlignment::Num.
    let mut p_pr_elems = Vec::new();
    find_wml_elements(&pkg.main_part().root, "pPr", &mut p_pr_elems);
    let p_with_num_tab = cascade.resolve_paragraph(None, Some(p_pr_elems[0]), None);
    assert_eq!(p_with_num_tab.tab_stops.len(), 1);
    assert_eq!(p_with_num_tab.tab_stops[0].alignment, TabStopAlignment::Num);
    assert!((p_with_num_tab.tab_stops[0].position_pt - 27.0).abs() < 1e-6);

    // lvlOverride with startOverride="5" and replacement <w:lvl> without <w:start> uses 5.
    let ov_no_start = resolver.advance("2", 0).expect("numId 2 ilvl 0");
    assert_eq!(ov_no_start.marker_text, "(5)");
    assert_eq!(ov_no_start.ordinal, Some(5));

    // lvlOverride with startOverride="5" and explicit <w:start w:val="9"> uses 9.
    let ov_explicit = resolver.advance("3", 0).expect("numId 3 ilvl 0");
    assert_eq!(ov_explicit.marker_text, "[9]");
    assert_eq!(ov_explicit.ordinal, Some(9));

    // Hanging (left=36, hanging=18) with nearer explicit "num" tab (27pt) uses 27pt.
    let nearer_tab = resolver.advance("1", 1).expect("ilvl 1");
    assert_eq!(nearer_tab.numbering_tab_stop_pt, Some(27.0));

    // Hanging (left=36, hanging=18) with farther explicit "num" tab (72pt) uses 36pt indent.
    let farther_tab = resolver.advance("1", 2).expect("ilvl 2");
    assert_eq!(farther_tab.numbering_tab_stop_pt, Some(36.0));

    // Non-hanging indent (left=36, firstLine=18, hanging=0) without tabs must NOT use left_pt.
    let non_hanging_no_tabs = resolver.advance("1", 3).expect("ilvl 3");
    assert_eq!(non_hanging_no_tabs.numbering_tab_stop_pt, None);

    // Non-hanging indent (left=36, hanging=0) with explicit "num" tab (54pt) uses 54pt.
    let non_hanging_with_tab = resolver.advance("1", 4).expect("ilvl 4");
    assert_eq!(non_hanging_with_tab.numbering_tab_stop_pt, Some(54.0));

    // When IgnoreIndentAsNumberingTabStop applies, ilvl 2 uses 72pt instead of 36pt.
    let settings_ignore = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:doNotUseIndentAsNumberingTabStop/></w:compat></w:settings>"#
    );
    let pkg_ignore = build_pkg(&doc, &styles, &settings_ignore, None, Some(&numbering));
    let compat_ignore = CompatibilityProfile::from_package(&pkg_ignore);
    let cascade_ignore = StyleCascade::from_package(&pkg_ignore, &theme, &compat_ignore);
    let mut resolver_ignore =
        NumberingResolver::from_package(&pkg_ignore, &compat_ignore, &cascade_ignore);
    let ignore_tab = resolver_ignore
        .advance("1", 2)
        .expect("ilvl 2 ignore indent");
    assert_eq!(ignore_tab.numbering_tab_stop_pt, Some(72.0));
}

#[test]
fn multilevel_chapter_numbering_links_headings_and_formats_in_layout() {
    use rocx_store::{
        LifecycleOp, MultilevelListSpec, TransactionOptions, TreePackageStore,
        list_numbering_definitions, validate_package_invariants,
    };

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Intro</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>Scope</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="Heading3"/></w:pPr><w:r><w:t>Detail</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="Normal"/></w:pPr><w:r><w:t>Body text</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Design</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>API</w:t></w:r></w:p>
            <w:sectPr/>
        </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
            <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/></w:style>
            <w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:basedOn w:val="Normal"/></w:style>
            <w:style w:type="paragraph" w:styleId="Heading3"><w:name w:val="heading 3"/><w:basedOn w:val="Normal"/></w:style>
        </w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg(&doc, &styles, &settings, None, None);
    let mut store = TreePackageStore::new(pkg);

    let chapter_spec = MultilevelListSpec::preset("headingChapter").expect("headingChapter preset");
    store
        .apply_lifecycle_op(
            &LifecycleOp::DefineMultilevelList {
                spec: chapter_spec,
                apply_to_paragraphs: Vec::new(),
                initial_level: 0,
            },
            TransactionOptions::interactive(),
        )
        .expect("define headingChapter list");
    validate_package_invariants(store.package()).expect("valid package invariants");

    let defs = list_numbering_definitions(store.package());
    assert_eq!(defs.len(), 1);
    assert!(defs[0].linked_styles.contains(&(0, "Heading1".to_owned())));
    assert!(defs[0].linked_styles.contains(&(1, "Heading2".to_owned())));

    let compat = CompatibilityProfile::from_package(store.package());
    let theme = ThemeCatalog::from_package(store.package());
    let cascade = StyleCascade::from_package(store.package(), &theme, &compat);
    let mut resolver = NumberingResolver::from_package(store.package(), &compat, &cascade);

    let mut paras = Vec::new();
    find_wml_elements(&store.package().main_part().root, "p", &mut paras);
    let mut markers = Vec::new();
    for p in &paras {
        let ppr = p
            .children
            .iter()
            .filter_map(|n| n.as_element())
            .find(|e| e.is_wml("pPr"));
        let style_id = ppr.and_then(|el| {
            el.children
                .iter()
                .filter_map(|n| n.as_element())
                .find(|c| c.is_wml("pStyle"))
                .and_then(|c| c.wml_attr("val"))
        });
        let resolved = cascade.resolve_paragraph(style_id, ppr.map(|v| &**v), None);
        if let (Some(num_id), Some(ilvl)) = (resolved.num_id.as_deref(), resolved.ilvl)
            && let Some(item) = resolver.advance(num_id, ilvl)
        {
            markers.push(item.marker_text);
        }
    }
    assert_eq!(markers, vec!["1", "1.1", "1.1.1", "2", "2.1"]);

    // Also verify named List Style + legal isLgl formatting.
    let mut legal_spec = MultilevelListSpec::preset("legal").expect("legal preset");
    legal_spec.style_id = Some("LegalList".to_owned());
    legal_spec.name = Some("Legal List".to_owned());
    let p_normal_id = paras[3].id;
    store
        .apply_lifecycle_op(
            &LifecycleOp::DefineMultilevelList {
                spec: legal_spec,
                apply_to_paragraphs: vec![p_normal_id],
                initial_level: 1,
            },
            TransactionOptions::interactive(),
        )
        .expect("define legal named list style");
    let defs_after = list_numbering_definitions(store.package());
    assert!(
        defs_after
            .iter()
            .any(|d| d.style_id.as_deref() == Some("LegalList")),
        "named numbering style must appear in list_numbering_definitions"
    );
    let cascade2 = StyleCascade::from_package(store.package(), &theme, &compat);
    let mut resolver2 = NumberingResolver::from_package(store.package(), &compat, &cascade2);
    let legal_num_id = cascade2
        .style_num_id("LegalList")
        .expect("LegalList style numId");
    let art1 = resolver2.advance(legal_num_id, 0).expect("Article I");
    let sec1 = resolver2.advance(legal_num_id, 1).expect("Section 1.1");
    assert_eq!(art1.marker_text, "Article I");
    assert_eq!(sec1.marker_text, "Section 1.1");

    assert!(store.undo().is_some());
    assert!(
        !list_numbering_definitions(store.package())
            .iter()
            .any(|d| d.style_id.as_deref() == Some("LegalList"))
    );
    assert!(store.redo().is_some());
    assert!(
        list_numbering_definitions(store.package())
            .iter()
            .any(|d| d.style_id.as_deref() == Some("LegalList"))
    );
}

#[test]
fn list_restart_set_value_and_continue_numbering_round_trip() {
    use rocx_store::{
        LifecycleOp, MultilevelListSpec, TransactionOptions, TreePackageStore,
        validate_package_invariants,
    };

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:r><w:t>One</w:t></w:r></w:p>
            <w:p><w:r><w:t>Two</w:t></w:r></w:p>
            <w:p><w:r><w:t>Break</w:t></w:r></w:p>
            <w:p><w:r><w:t>ThreeOrTen</w:t></w:r></w:p>
            <w:p><w:r><w:t>FourOrEleven</w:t></w:r></w:p>
            <w:sectPr/>
        </w:body></w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_pkg(&doc, &styles, &settings, None, None);
    let mut store = TreePackageStore::new(pkg);

    let mut paras = Vec::new();
    find_wml_elements(&store.package().main_part().root, "p", &mut paras);
    let p_ids: Vec<_> = paras.iter().map(|p| p.id).collect();

    store
        .apply_lifecycle_op(
            &LifecycleOp::DefineMultilevelList {
                spec: MultilevelListSpec::preset("decimalOutline").expect("decimalOutline"),
                apply_to_paragraphs: vec![p_ids[0], p_ids[1], p_ids[3], p_ids[4]],
                initial_level: 0,
            },
            TransactionOptions::interactive(),
        )
        .expect("apply decimalOutline");

    // Restart at 10 on p_ids[3] (propagates to contiguous p_ids[4]).
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetListNumberingValue {
                paragraph_id: p_ids[3],
                restart: true,
                start_value: 10,
            },
            TransactionOptions::interactive(),
        )
        .expect("restart numbering at 10");
    validate_package_invariants(store.package()).expect("valid after restart");

    let collect_markers = |pkg: &OoxmlPackage| -> Vec<String> {
        let compat = CompatibilityProfile::from_package(pkg);
        let theme = ThemeCatalog::from_package(pkg);
        let cascade = StyleCascade::from_package(pkg, &theme, &compat);
        let mut resolver = NumberingResolver::from_package(pkg, &compat, &cascade);
        let mut ps = Vec::new();
        find_wml_elements(&pkg.main_part().root, "p", &mut ps);
        let mut out = Vec::new();
        for p in &ps {
            let ppr = p
                .children
                .iter()
                .filter_map(|n| n.as_element())
                .find(|e| e.is_wml("pPr"));
            let resolved = cascade.resolve_paragraph(None, ppr.map(|v| &**v), None);
            if let (Some(num_id), Some(ilvl)) = (resolved.num_id.as_deref(), resolved.ilvl)
                && let Some(item) = resolver.advance(num_id, ilvl)
            {
                out.push(item.marker_text);
            }
        }
        out
    };

    assert_eq!(collect_markers(store.package()), vec!["1", "2", "10", "11"]);

    // Continue numbering on p_ids[3] reconnects to p_ids[1]'s numId.
    store
        .apply_lifecycle_op(
            &LifecycleOp::SetListNumberingValue {
                paragraph_id: p_ids[3],
                restart: false,
                start_value: 0,
            },
            TransactionOptions::interactive(),
        )
        .expect("continue numbering");
    validate_package_invariants(store.package()).expect("valid after continue");
    assert_eq!(collect_markers(store.package()), vec!["1", "2", "3", "4"]);

    assert!(store.undo().is_some());
    assert_eq!(collect_markers(store.package()), vec!["1", "2", "10", "11"]);
    assert!(store.redo().is_some());
    assert_eq!(collect_markers(store.package()), vec!["1", "2", "3", "4"]);
}
