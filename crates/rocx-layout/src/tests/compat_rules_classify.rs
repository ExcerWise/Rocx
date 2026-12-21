use super::*;

#[test]
fn compat_rules_classify_legacy_modern_and_ambiguous_settings() {
    let word_uri = "http://schemas.microsoft.com/office/word";
    let min_doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let min_styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);

    let settings_15 = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:splitPgBreakAndParaMark/><w:compatSetting w:name="compatibilityMode" w:uri="{word_uri}" w:val="15"/></w:compat></w:settings>"#
    );
    let pkg_15 = build_test_pkg(&min_doc, &min_styles, &settings_15, None, None);
    let prof_15 = CompatibilityProfile::from_package(&pkg_15);
    assert_eq!(prof_15.mode_class(), CompatibilityModeClass::Modern);
    assert!(prof_15.applies(CompatibilityRule::OptionalLigatures));
    assert!(!prof_15.applies(CompatibilityRule::PageBreakMarkOnNextPage));

    let settings_12 = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:splitPgBreakAndParaMark/><w:compatSetting w:name="compatibilityMode" w:uri="{word_uri}" w:val="12"/></w:compat></w:settings>"#
    );
    let pkg_12 = build_test_pkg(&min_doc, &min_styles, &settings_12, None, None);
    let prof_12 = CompatibilityProfile::from_package(&pkg_12);
    assert_eq!(prof_12.mode_class(), CompatibilityModeClass::Legacy);
    assert!(!prof_12.applies(CompatibilityRule::OptionalLigatures));
    assert!(prof_12.applies(CompatibilityRule::PageBreakMarkOnNextPage));

    let settings_12_ot = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="{word_uri}" w:val="12"/><w:compatSetting w:name="enableOpenTypeFeatures" w:uri="{word_uri}" w:val="1"/></w:compat></w:settings>"#
    );
    let pkg_12_ot = build_test_pkg(&min_doc, &min_styles, &settings_12_ot, None, None);
    let prof_12_ot = CompatibilityProfile::from_package(&pkg_12_ot);
    assert!(prof_12_ot.applies(CompatibilityRule::OptionalLigatures));

    let settings_ambiguous = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="{word_uri}" w:val="15"/><w:compatSetting w:name="enableOpenTypeFeatures" w:uri="{word_uri}" w:val="1"/><w:compatSetting w:name="enableOpenTypeFeatures" w:uri="{word_uri}" w:val="0"/></w:compat></w:settings>"#
    );
    let pkg_ambig = build_test_pkg(&min_doc, &min_styles, &settings_ambiguous, None, None);
    let prof_ambig = CompatibilityProfile::from_package(&pkg_ambig);
    assert_eq!(
        prof_ambig.open_type_features_state(),
        SettingState::Ambiguous
    );
    assert!(!prof_ambig.applies(CompatibilityRule::OptionalLigatures));
}

#[test]
fn style_cascade_resolves_doc_defaults_based_on_and_table_hierarchy() {
    let word_uri = "http://schemas.microsoft.com/office/word";
    let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:docDefaults>
                    <w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri"/><w:sz w:val="20"/></w:rPr></w:rPrDefault>
                    <w:pPrDefault><w:pPr><w:spacing w:after="160" w:line="259" w:lineRule="auto"/></w:pPr></w:pPrDefault>
                </w:docDefaults>
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:name w:val="Normal"/>
                    <w:pPr><w:jc w:val="left"/></w:pPr>
                    <w:rPr><w:sz w:val="24"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="Heading1">
                    <w:name w:val="heading 1"/>
                    <w:basedOn w:val="Normal"/>
                    <w:pPr><w:spacing w:before="240"/></w:pPr>
                    <w:rPr><w:b/><w:sz w:val="32"/></w:rPr>
                </w:style>
                <w:style w:type="character" w:styleId="AccentChar">
                    <w:name w:val="Accent Char"/>
                    <w:rPr><w:i/><w:color w:val="1F4E79"/></w:rPr>
                </w:style>
                <w:style w:type="table" w:styleId="CustomTable">
                    <w:name w:val="Custom Table"/>
                    <w:pPr><w:jc w:val="center"/></w:pPr>
                    <w:rPr><w:sz w:val="18"/></w:rPr>
                </w:style>
            </w:styles>"#
    );

    let settings_legacy = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg_legacy = build_test_pkg(&doc, &styles, &settings_legacy, None, None);
    let theme_legacy = ThemeCatalog::from_package(&pkg_legacy);
    let compat_legacy = CompatibilityProfile::from_package(&pkg_legacy);
    let cascade_legacy = StyleCascade::from_package(&pkg_legacy, &theme_legacy, &compat_legacy);

    let heading_p = cascade_legacy.resolve_paragraph(Some("Heading1"), None, None);
    assert!((heading_p.space_before_pt - 12.0).abs() < 1e-6);
    assert!((heading_p.space_after_pt - 8.0).abs() < 1e-6);
    assert!((heading_p.default_run_style.font_size_pt - 16.0).abs() < 1e-3);
    assert!(heading_p.default_run_style.is_bold());

    let run_styled =
        cascade_legacy.resolve_run(&heading_p.default_run_style, Some("AccentChar"), None);
    assert!(run_styled.is_bold());
    assert!(run_styled.is_italic());
    assert_eq!(run_styled.color, Some(RgbColor::new(0x1F, 0x4E, 0x79)));

    // Without overrideTableStyleFontSizeAndJustification, table style size (9pt) and center alignment
    // override Normal (12pt, left).
    let cell_ctx = TableCellStyleContext {
        table_style_id: Some("CustomTable"),
        tbl_look: TableLookFlags::default(),
        row_index: 0,
        row_count: 1,
        col_index: 0,
        col_count: 1,
    };
    let cell_p_legacy = cascade_legacy.resolve_paragraph(None, None, Some(&cell_ctx));
    assert!((cell_p_legacy.default_run_style.font_size_pt - 9.0).abs() < 1e-3);

    // With overrideTableStyleFontSizeAndJustification=1, Normal keeps 12pt and left alignment.
    let settings_strict = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:compatSetting w:name="overrideTableStyleFontSizeAndJustification" w:uri="{word_uri}" w:val="1"/></w:compat></w:settings>"#
    );
    let pkg_strict = build_test_pkg(&doc, &styles, &settings_strict, None, None);
    let compat_strict = CompatibilityProfile::from_package(&pkg_strict);
    let cascade_strict = StyleCascade::from_package(&pkg_strict, &theme_legacy, &compat_strict);
    let cell_p_strict = cascade_strict.resolve_paragraph(None, None, Some(&cell_ctx));
    assert!((cell_p_strict.default_run_style.font_size_pt - 12.0).abs() < 1e-3);
}

#[test]
fn theme_color_transforms_apply_tint_and_shade() {
    let a_ns = rocx_store::DRAWINGML_NS;
    let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let theme_xml = format!(
        r#"<a:theme xmlns:a="{a_ns}" name="Office Theme">
                <a:themeElements>
                    <a:clrScheme name="Office">
                        <a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1>
                        <a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1>
                        <a:dk2><a:srgbClr val="44546A"/></a:dk2>
                        <a:lt2><a:srgbClr val="E7E6E6"/></a:lt2>
                        <a:accent1><a:srgbClr val="4472C4"/></a:accent1>
                        <a:accent2><a:srgbClr val="ED7D31"/></a:accent2>
                        <a:accent3><a:srgbClr val="A5A5A5"/></a:accent3>
                        <a:accent4><a:srgbClr val="FFC000"/></a:accent4>
                        <a:accent5><a:srgbClr val="5B9BD5"/></a:accent5>
                        <a:accent6><a:srgbClr val="70AD47"/></a:accent6>
                        <a:hlink><a:srgbClr val="0563C1"/></a:hlink>
                        <a:folHlink><a:srgbClr val="954F72"/></a:folHlink>
                    </a:clrScheme>
                    <a:fontScheme name="Office">
                        <a:majorFont>
                            <a:latin typeface="Calibri Light"/>
                            <a:ea typeface=""/>
                            <a:cs typeface=""/>
                        </a:majorFont>
                        <a:minorFont>
                            <a:latin typeface="Calibri"/>
                            <a:ea typeface=""/>
                            <a:cs typeface=""/>
                        </a:minorFont>
                    </a:fontScheme>
                </a:themeElements>
            </a:theme>"#
    );
    let pkg = build_test_pkg(&doc, &styles, &settings, Some(&theme_xml), None);
    let theme = ThemeCatalog::from_package(&pkg);
    let accent1 = theme.resolve_color("accent1").expect("accent1 present");
    assert_eq!(accent1, RgbColor::new(0x44, 0x72, 0xC4));
    let tinted = apply_theme_tint_shade(accent1, Some("33"), None);
    assert_eq!(tinted, RgbColor::new(0xDA, 0xE3, 0xF3));
    let shaded = apply_theme_tint_shade(accent1, None, Some("BF"));
    assert_eq!(shaded, RgbColor::new(0x2F, 0x54, 0x96));
    assert!(shaded.r < accent1.r && shaded.g < accent1.g && shaded.b < accent1.b);
    // When both tint and shade are provided, ECMA-376 §17.3.2.6 ignores shade.
    assert_eq!(
        apply_theme_tint_shade(accent1, Some("33"), Some("BF")),
        tinted
    );
    assert_eq!(theme.resolve_font("+mj-lt"), Some("Calibri Light"));
    assert_eq!(theme.resolve_font("+mn-lt"), Some("Calibri"));
}

#[test]
fn numbering_resolver_computes_multilevel_counters_and_restarts() {
    let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:doNotUseIndentAsNumberingTabStop/></w:compat></w:settings>"#
    );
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
                        <w:lvlText w:val="%1.%2"/>
                        <w:suff w:val="space"/>
                        <w:pPr><w:ind w:left="1440" w:hanging="360"/></w:pPr>
                    </w:lvl>
                    <w:lvl w:ilvl="2">
                        <w:start w:val="1"/>
                        <w:numFmt w:val="lowerRoman"/>
                        <w:lvlText w:val="(%3)"/>
                        <w:lvlRestart w:val="0"/>
                        <w:suff w:val="nothing"/>
                    </w:lvl>
                </w:abstractNum>
                <w:abstractNum w:abstractNumId="2">
                    <w:lvl w:ilvl="0">
                        <w:numFmt w:val="bullet"/>
                        <w:lvlText w:val="•"/>
                    </w:lvl>
                </w:abstractNum>
                <w:num w:numId="10"><w:abstractNumId w:val="1"/></w:num>
                <w:num w:numId="11">
                    <w:abstractNumId w:val="1"/>
                    <w:lvlOverride w:ilvl="0"><w:startOverride w:val="5"/></w:lvlOverride>
                </w:num>
                <w:num w:numId="20"><w:abstractNumId w:val="2"/></w:num>
            </w:numbering>"#
    );
    let pkg = build_test_pkg(&doc, &styles, &settings, None, Some(&numbering));
    let compat = CompatibilityProfile::from_package(&pkg);
    let theme = ThemeCatalog::from_package(&pkg);
    let cascade = StyleCascade::from_package(&pkg, &theme, &compat);
    let mut resolver = NumberingResolver::from_package(&pkg, &compat, &cascade);

    let a = resolver.advance("10", 0).expect("1.");
    assert_eq!(a.marker_text, "1.");
    assert_eq!(a.suffix, NumberingSuffix::Tab);
    assert!(!a.uses_indent_tab_stop);

    let b = resolver.advance("10", 1).expect("1.1");
    assert_eq!(b.marker_text, "1.1");
    assert_eq!(b.suffix, NumberingSuffix::Space);

    let c = resolver.advance("10", 2).expect("(i)");
    assert_eq!(c.marker_text, "(i)");
    assert_eq!(c.suffix, NumberingSuffix::Nothing);

    let d = resolver.advance("10", 0).expect("2.");
    assert_eq!(d.marker_text, "2.");

    // lvlRestart=0 keeps level 2 continuing at (ii), whereas level 1 restarted to 2.1.
    let e = resolver.advance("10", 1).expect("2.1");
    assert_eq!(e.marker_text, "2.1");
    let f = resolver.advance("10", 2).expect("(ii)");
    assert_eq!(f.marker_text, "(ii)");

    // lvlOverride startOverride=5 restarts level 0 to 5.
    let g = resolver.advance("11", 0).expect("5.");
    assert_eq!(g.marker_text, "5.");

    let bullet = resolver.advance("20", 0).expect("bullet");
    assert_eq!(bullet.marker_text, "•");
}

#[test]
fn contextual_spacing_collapses_matching_adjacent_styles() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:pStyle w:val="Normal"/></w:pPr><w:r><w:t>Intro</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="ListItem"/></w:pPr><w:r><w:t>Item 1</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="ListItem"/></w:pPr><w:r><w:t>Item 2</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="OtherItem"/></w:pPr><w:r><w:t>Other</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Normal"/></w:pPr><w:r><w:t>Outro</w:t></w:r></w:p>
            </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:name w:val="Normal"/>
                    <w:pPr><w:spacing w:before="120" w:after="200"/></w:pPr>
                    <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="ListItem">
                    <w:name w:val="ListItem"/>
                    <w:basedOn w:val="Normal"/>
                    <w:pPr><w:contextualSpacing/><w:spacing w:before="240" w:after="240"/></w:pPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="OtherItem">
                    <w:name w:val="OtherItem"/>
                    <w:basedOn w:val="Normal"/>
                    <w:pPr><w:contextualSpacing/><w:spacing w:before="240" w:after="240"/></w:pPr>
                </w:style>
            </w:styles>"#
    );
    let settings_auto = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg_auto = build_test_pkg(&doc, &styles, &settings_auto, None, None);
    let measurer = bundled_measurer();
    let layout_auto =
        crate::layout_document_full(&pkg_auto, &measurer, None, &crate::LayoutOptions::default())
            .expect("layout auto spacing");
    let ps = collect_paragraphs(&layout_auto, 0);
    assert_eq!(ps.len(), 5);
    // p0 (Normal after=10) -> p1 (ListItem before=12): non-matching styles -> max(10, 12) = 12pt.
    assert!((ps[1].content_rect.y0 - ps[0].content_rect.y1 - 12.0).abs() < 1e-4);
    // p1 (ListItem) -> p2 (ListItem): matching styles + contextualSpacing -> 0pt gap.
    assert_eq!(ps[1].space_after_collapsed_pt, 0.0);
    assert_eq!(ps[2].space_before_collapsed_pt, 0.0);
    assert!(ps[1].contextual_spacing_applied);
    assert!(ps[2].contextual_spacing_applied);
    assert!((ps[2].content_rect.y0 - ps[1].content_rect.y1).abs() < 1e-4);
    // p2 (ListItem) -> p3 (OtherItem): distinct styles -> max(12, 12) = 12pt gap.
    assert!((ps[3].content_rect.y0 - ps[2].content_rect.y1 - 12.0).abs() < 1e-4);

    // With FixedParagraphSpacing (doNotUseHTMLParagraphAutoSpacing), non-collapsed gaps add
    // (10 + 12 = 22pt between p0 and p1), while contextualSpacing still collapses matching styles.
    let settings_fixed = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:doNotUseHTMLParagraphAutoSpacing/></w:compat></w:settings>"#
    );
    let pkg_fixed = build_test_pkg(&doc, &styles, &settings_fixed, None, None);
    let layout_fixed = crate::layout_document_full(
        &pkg_fixed,
        &measurer,
        None,
        &crate::LayoutOptions::default(),
    )
    .expect("layout fixed spacing");
    let ps_fixed = collect_paragraphs(&layout_fixed, 0);
    assert!((ps_fixed[1].content_rect.y0 - ps_fixed[0].content_rect.y1 - 22.0).abs() < 1e-4);
    assert!((ps_fixed[2].content_rect.y0 - ps_fixed[1].content_rect.y1).abs() < 1e-4);
}

#[test]
fn paragraph_following_table_preserves_space_before() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:tbl>
                    <w:tblPr><w:tblW w:w="4000" w:type="dxa"/></w:tblPr>
                    <w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid>
                    <w:tr><w:tc><w:p><w:r><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
                <w:p>
                    <w:pPr><w:spacing w:before="240" w:after="0"/></w:pPr>
                    <w:r><w:t>After Table</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout =
        crate::layout_document_full(&pkg, &measurer, None, &crate::LayoutOptions::default())
            .expect("layout");
    let blocks = &layout.pages[0].columns[0].blocks;
    assert_eq!(blocks.len(), 2);
    let tbl_y1 = blocks[0].rect().y1;
    let crate::BlockBox::Paragraph(after_p) = &blocks[1] else {
        panic!("expected paragraph after table");
    };
    assert!(
        (after_p.space_before_collapsed_pt - 12.0).abs() < 1e-4,
        "paragraph after table must preserve 12pt space_before, got {}",
        after_p.space_before_collapsed_pt
    );
    assert!(
        (after_p.content_rect.y0 - tbl_y1 - 12.0).abs() < 0.25,
        "paragraph after table must sit 12pt below table bottom (tbl_y1={tbl_y1}, p_y0={})",
        after_p.content_rect.y0
    );
}

#[test]
fn hidden_vanish_runs_produce_zero_width_and_preserve_utf16_mapping() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:r><w:t>abc</w:t></w:r>
                    <w:r><w:rPr><w:vanish/></w:rPr><w:t>xyz</w:t></w:r>
                    <w:r><w:t>def</w:t></w:r>
                </w:p>
                <w:p><w:r><w:t>abcdef</w:t></w:r></w:p>
            </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr>
                </w:style>
            </w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout =
        crate::layout_document_full(&pkg, &measurer, None, &crate::LayoutOptions::default())
            .expect("layout vanish");
    let ps = collect_paragraphs(&layout, 0);
    assert_eq!(ps.len(), 2);
    let p_vanish = ps[0];
    let p_plain = ps[1];

    assert_eq!(p_vanish.utf16_len, 9);
    assert!((p_vanish.lines[0].rect.width() - p_plain.lines[0].rect.width()).abs() < 1e-4);

    let runs = &p_vanish.lines[0].runs;
    let r_abc = runs
        .iter()
        .find(|r| r.utf16_start == 0 && r.utf16_len == 3)
        .expect("abc run");
    let r_hidden = runs
        .iter()
        .find(|r| r.utf16_start == 3 && r.utf16_len == 3)
        .expect("hidden xyz run");
    let r_def = runs
        .iter()
        .find(|r| r.utf16_start == 6 && r.utf16_len == 3)
        .expect("def run");
    assert_eq!(r_hidden.kind, crate::PositionedRunKind::Hidden);
    assert_eq!(r_hidden.width_pt, 0.0);
    assert!(r_hidden.glyphs.is_empty());
    assert!((r_hidden.x_pt - (r_abc.x_pt + r_abc.width_pt)).abs() < 1e-6);
    assert!((r_def.x_pt - (r_abc.x_pt + r_abc.width_pt)).abs() < 1e-6);
}

#[test]
fn tab_stops_and_dot_leaders_align_right_center_and_decimal() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:tabs><w:tab w:val="right" w:leader="dot" w:pos="7200"/></w:tabs></w:pPr>
                    <w:r><w:t>Chapter 1</w:t><w:tab/><w:t>12</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:tabs><w:tab w:val="center" w:pos="3600"/></w:tabs></w:pPr>
                    <w:r><w:t>A</w:t><w:tab/><w:t>CENTER</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:tabs><w:tab w:val="decimal" w:pos="5760"/></w:tabs></w:pPr>
                    <w:r><w:t>X</w:t><w:tab/><w:t>123.45</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:tabs><w:tab w:val="decimal" w:pos="5760"/></w:tabs></w:pPr>
                    <w:r><w:t>Y</w:t><w:tab/><w:t>9.8</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:tabs><w:tab w:val="num" w:pos="1440"/><w:tab w:val="bar" w:pos="2880"/></w:tabs></w:pPr>
                    <w:r><w:t>K</w:t><w:tab/><w:t>Val</w:t></w:r>
                </w:p>
            </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr>
                </w:style>
            </w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout =
        crate::layout_document_full(&pkg, &measurer, None, &crate::LayoutOptions::default())
            .expect("layout tabs");
    let col_left = layout.pages[0].columns[0].rect.x0;
    let ps = collect_paragraphs(&layout, 0);
    assert_eq!(ps.len(), 5);

    // Right-aligned dot leader up to 360pt.
    let l0 = &ps[0].lines[0];
    let right_run = l0.runs.last().expect("right aligned 12");
    assert!(((right_run.x_pt + right_run.width_pt) - (col_left + 360.0)).abs() < 1e-3);
    assert_eq!(l0.tab_leaders.len(), 1);
    assert_eq!(l0.tab_leaders[0].leader, crate::TabStopLeader::Dot);
    assert_eq!(l0.tab_leaders[0].leader_char, '.');
    assert!(l0.tab_leaders[0].glyph_count > 0);

    // Center-aligned tab at 180pt.
    let l1 = &ps[1].lines[0];
    let center_run = l1.runs.last().expect("center run");
    let mid = center_run.x_pt + center_run.width_pt * 0.5;
    assert!((mid - (col_left + 180.0)).abs() < 1e-3);

    // Decimal tabs align the `.` glyph at 288pt across both lines.
    let dec_run_a = ps[2].lines[0].runs.last().expect("123.45");
    let dec_run_b = ps[3].lines[0].runs.last().expect("9.8");
    let dot_a_x = f64::from(dec_run_a.glyphs[3].x_pt);
    let dot_b_x = f64::from(dec_run_b.glyphs[1].x_pt);
    assert!((dot_a_x - (col_left + 288.0)).abs() < 1e-3);
    assert!((dot_b_x - (col_left + 288.0)).abs() < 1e-3);

    // Num tab aligns left at 72pt; Bar tab emits vertical rule at 144pt.
    let num_run = ps[4].lines[0].runs.last().expect("Val");
    assert!((num_run.x_pt - (col_left + 72.0)).abs() < 1e-3);
    assert!(
        ps[4].lines[0]
            .inline_borders
            .iter()
            .chain(ps[4].borders.iter())
            .any(|b| b.edge == crate::BorderEdgeKind::Bar
                && (b.rect.x0 - (col_left + 144.0)).abs() < 1e-3)
    );
}

#[test]
fn two_pass_settlement_resolves_page_numpages_and_toc_leaders() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                    <w:r><w:instrText xml:space="preserve"> TOC \o "1-3" \h \z \u </w:instrText></w:r>
                    <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                    <w:r><w:fldChar w:fldCharType="end"/></w:r>
                </w:p>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Heading 1</w:t></w:r></w:p>
                <w:p>
                    <w:r><w:t>Page </w:t></w:r>
                    <w:fldSimple w:instr="PAGE"><w:r><w:t>0</w:t></w:r></w:fldSimple>
                    <w:r><w:t> of </w:t></w:r>
                    <w:fldSimple w:instr="NUMPAGES"><w:r><w:t>0</w:t></w:r></w:fldSimple>
                    <w:fldSimple w:instr='TC "Skipped TC" \l 1'/>
                    <w:fldSimple w:instr='XE "Hidden Index"'/>
                </w:p>
                <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Heading 2</w:t></w:r></w:p>
                <w:p>
                    <w:r><w:t>Page </w:t></w:r>
                    <w:fldSimple w:instr="PAGE"><w:r><w:t>0</w:t></w:r></w:fldSimple>
                    <w:r><w:t> of </w:t></w:r>
                    <w:fldSimple w:instr="NUMPAGES"><w:r><w:t>0</w:t></w:r></w:fldSimple>
                </w:p>
            </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="Heading1">
                    <w:name w:val="heading 1"/>
                    <w:basedOn w:val="Normal"/>
                    <w:pPr><w:outlineLvl w:val="0"/></w:pPr>
                    <w:rPr><w:b/><w:sz w:val="32"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="TOC1">
                    <w:name w:val="toc 1"/>
                    <w:basedOn w:val="Normal"/>
                </w:style>
            </w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout =
        crate::layout_document_full(&pkg, &measurer, None, &crate::LayoutOptions::default())
            .expect("two pass settlement");

    assert_eq!(layout.pages.len(), 2);
    assert_eq!(layout.toc_entries.len(), 2);
    assert_eq!(layout.toc_entries[0].title, "Heading 1");
    assert_eq!(layout.toc_entries[0].page_number, "1");
    assert_eq!(layout.toc_entries[1].title, "Heading 2");
    assert_eq!(layout.toc_entries[1].page_number, "2");
    assert_eq!(layout.index_entries.len(), 1);
    assert_eq!(layout.index_entries[0].text, "Hidden Index");

    // Verify Page 1 TOC lines fit on a single line each with title, dot leader, and right-flush page number.
    let p0_paras = collect_paragraphs(&layout, 0);
    assert!(p0_paras.len() >= 4);
    let expected_right_edge = layout.pages[0].columns[0].rect.x1;
    assert_single_line_toc_item(p0_paras[0], expected_right_edge);
    assert_single_line_toc_item(p0_paras[1], expected_right_edge);

    // Verify PAGE / NUMPAGES settled on Page 1 ("1", "2") and Page 2 ("2", "2").
    let body_p1 = p0_paras[3];
    let field_runs_p1: Vec<_> = body_p1.lines[0]
        .runs
        .iter()
        .filter(|r| r.kind == crate::PositionedRunKind::FieldResult)
        .collect();
    assert_eq!(field_runs_p1.len(), 2);
    assert_eq!(field_runs_p1[0].glyphs.len(), 1);
    assert_eq!(field_runs_p1[1].glyphs.len(), 1);
    assert_ne!(
        field_runs_p1[0].glyphs[0].glyph_id,
        field_runs_p1[1].glyphs[0].glyph_id
    );

    let p1_paras = collect_paragraphs(&layout, 1);
    let body_p2 = p1_paras.last().expect("page 2 body");
    let field_runs_p2: Vec<_> = body_p2.lines[0]
        .runs
        .iter()
        .filter(|r| r.kind == crate::PositionedRunKind::FieldResult)
        .collect();
    assert_eq!(field_runs_p2.len(), 2);
    assert_eq!(
        field_runs_p2[0].glyphs[0].glyph_id,
        field_runs_p2[1].glyphs[0].glyph_id
    );
}

#[test]
fn bidi_mixed_paragraph_reorders_visual_runs_while_keeping_logical_offsets() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:bidi/><w:jc w:val="left"/></w:pPr>
                    <w:r><w:t>שלום Hello עולם</w:t></w:r>
                </w:p>
            </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial" w:cs="Arial"/><w:sz w:val="24"/></w:rPr>
                </w:style>
            </w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout =
        crate::layout_document_full(&pkg, &measurer, None, &crate::LayoutOptions::default())
            .expect("bidi layout");
    let col_right = layout.pages[0].columns[0].rect.x1;
    let ps = collect_paragraphs(&layout, 0);
    assert_eq!(ps.len(), 1);
    let p = ps[0];
    assert!(p.is_rtl);
    assert_eq!(p.utf16_len, 15);
    let line = &p.lines[0];
    assert!(line.runs.len() >= 3);

    // Visual order left-to-right on screen: "עולם" (logical 11..15) -> "Hello" (logical 5..10) -> "שלום" (logical 0..4).
    let first_visual = &line.runs[0];
    let ltr_visual = line.runs.iter().find(|r| !r.is_rtl).expect("LTR Hello run");
    let last_visual = line.runs.last().expect("rightmost run");

    assert!(first_visual.is_rtl);
    assert_eq!(first_visual.utf16_start, 11);
    assert_eq!(first_visual.utf16_len, 4);

    assert_eq!(ltr_visual.utf16_start, 5);
    assert_eq!(ltr_visual.utf16_len, 5);

    assert!(last_visual.is_rtl);
    assert_eq!(last_visual.utf16_start, 0);
    assert_eq!(last_visual.utf16_len, 4);

    assert!(first_visual.x_pt < ltr_visual.x_pt);
    assert!(ltr_visual.x_pt < last_visual.x_pt);
    assert!(((last_visual.x_pt + last_visual.width_pt) - col_right).abs() < 1e-3);

    // Inside RTL visual run, glyph clusters descend logically while x_pt ascends visually.
    assert!(last_visual.glyphs.len() == 4);
    assert!(last_visual.glyphs[0].cluster_utf16 > last_visual.glyphs[3].cluster_utf16);
    assert!(last_visual.glyphs[0].x_pt < last_visual.glyphs[3].x_pt);
}

#[test]
fn bidi_alignment_matches_word_for_all_jc_variants() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:bidi/></w:pPr><w:r><w:t>NONE</w:t></w:r></w:p>
                <w:p><w:pPr><w:bidi/><w:jc w:val="left"/></w:pPr><w:r><w:t>LEFT</w:t></w:r></w:p>
                <w:p><w:pPr><w:bidi/><w:jc w:val="right"/></w:pPr><w:r><w:t>RIGHT</w:t></w:r></w:p>
                <w:p><w:pPr><w:bidi/><w:jc w:val="start"/></w:pPr><w:r><w:t>START</w:t></w:r></w:p>
                <w:p><w:pPr><w:bidi/><w:jc w:val="end"/></w:pPr><w:r><w:t>END</w:t></w:r></w:p>
                <w:p><w:pPr><w:bidi/><w:jc w:val="both"/></w:pPr><w:r><w:t>BOTH</w:t></w:r></w:p>
            </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial" w:cs="Arial"/><w:sz w:val="24"/></w:rPr>
                </w:style>
            </w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout =
        crate::layout_document_full(&pkg, &measurer, None, &crate::LayoutOptions::default())
            .expect("bidi alignment layout");
    let col_left = layout.pages[0].columns[0].rect.x0;
    let col_right = layout.pages[0].columns[0].rect.x1;
    let ps = collect_paragraphs(&layout, 0);
    assert_eq!(ps.len(), 6);

    let expect_right = |idx: usize, label: &str| {
        let line = &ps[idx].lines[0];
        let max_x = line
            .runs
            .iter()
            .map(|r| r.x_pt + r.width_pt)
            .reduce(f64::max)
            .expect("run");
        assert!(
            (max_x - col_right).abs() < 1.0,
            "{label} expected right edge ~{col_right}, got {max_x}"
        );
    };
    let expect_left = |idx: usize, label: &str| {
        let line = &ps[idx].lines[0];
        let min_x = line
            .runs
            .iter()
            .map(|r| r.x_pt)
            .reduce(f64::min)
            .expect("run");
        assert!(
            (min_x - col_left).abs() < 1.0,
            "{label} expected left edge ~{col_left}, got {min_x}"
        );
    };

    expect_right(0, "bidi + no jc");
    expect_right(1, "bidi + jc=left");
    expect_left(2, "bidi + jc=right");
    expect_right(3, "bidi + jc=start");
    expect_left(4, "bidi + jc=end");
    expect_right(5, "bidi + jc=both (single line)");
}

#[test]
fn resolved_run_style_cascades_w14_opentype_and_stays_under_96_bytes() {
    use rocx_contracts::{
        FontVariationCoord, OpenTypeFeatureSettings, OpenTypeLigatures, OpenTypeNumForm,
        OpenTypeNumSpacing,
    };
    use rocx_store::{ROCX_EXT_NS, W14_NS};

    use crate::{PositionedRun, ResolvedRunStyle};

    assert!(std::mem::size_of::<ResolvedRunStyle>() <= 96);
    assert!(std::mem::size_of::<PositionedRun>() <= 160);

    let base_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:pPr><w:pStyle w:val="TypoPara"/></w:pPr><w:r><w:t>office 123</w:t></w:r></w:p></w:body></w:document>"#
    );
    let base_styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:rPr><w:rFonts w:ascii="Carlito" w:hAnsi="Carlito"/><w:sz w:val="24"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="TypoPara"><w:basedOn w:val="Normal"/></w:style>
            </w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let base_pkg = build_test_pkg(&base_doc, &base_styles, &settings, None, None);

    let typo_styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}" xmlns:rocx="{ROCX_EXT_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:rPr><w:rFonts w:ascii="Carlito" w:hAnsi="Carlito"/><w:sz w:val="24"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="TypoPara">
                    <w:basedOn w:val="Normal"/>
                    <w:rPr>
                        <w14:ligatures w14:val="standardContextual"/>
                        <w14:numForm w14:val="oldStyle"/>
                        <w14:numSpacing w14:val="tabular"/>
                        <w14:cntxtAlts w14:val="1"/>
                        <w14:stylisticSets><w14:styleSet w14:id="1" w14:val="on"/><w14:styleSet w14:id="3" w14:val="on"/></w14:stylisticSets>
                        <rocx:fontVars><rocx:axis tag="wght" val="625"/></rocx:fontVars>
                    </w:rPr>
                </w:style>
            </w:styles>"#
    );
    let typo_pkg = build_test_pkg(&base_doc, &typo_styles, &settings, None, None);

    let theme = ThemeCatalog::from_package(&typo_pkg);
    let compat = CompatibilityProfile::from_package(&typo_pkg);
    let cascade = StyleCascade::from_package(&typo_pkg, &theme, &compat);
    let para_elem = typo_pkg.main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap();
    let para_style = cascade.resolve_paragraph(Some("TypoPara"), None, None);
    assert_eq!(
        para_style.default_run_style.opentype(),
        OpenTypeFeatureSettings {
            ligatures: Some(OpenTypeLigatures::StandardContextual),
            num_form: OpenTypeNumForm::OldStyle,
            num_spacing: OpenTypeNumSpacing::Tabular,
            contextual_alternates: Some(true),
            stylistic_sets: (1 << 0) | (1 << 2),
        }
    );
    let expected_var = FontVariationCoord::new(*b"wght", 625.0).unwrap();
    assert_eq!(
        para_style
            .default_run_style
            .variations()
            .map(|v| v.as_ref()),
        Some(&[expected_var][..])
    );

    let run_elem = para_elem.children[1].as_element().unwrap();
    let run_style = cascade.resolve_run(&para_style.default_run_style, None, None);
    assert_eq!(
        run_style.opentype(),
        para_style.default_run_style.opentype()
    );
    let _ = run_elem;

    let measurer = bundled_measurer();
    let layout_base =
        crate::layout_document_full(&base_pkg, &measurer, None, &crate::LayoutOptions::default())
            .expect("base layout");
    let layout_typo =
        crate::layout_document_full(&typo_pkg, &measurer, None, &crate::LayoutOptions::default())
            .expect("typo layout");
    assert_ne!(layout_base.layout_hash(), layout_typo.layout_hash());

    let typo_paras = collect_paragraphs(&layout_typo, 0);
    let first_run = &typo_paras[0].lines[0].runs[0];
    assert_eq!(first_run.variation_coords(), &[expected_var][..]);
}

#[test]
fn page_one_first_paragraph_applies_space_before_while_overflow_page_suppresses_it() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr>
                </w:style>
            </w:styles>"#
    );
    let settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>"#
    );
    // Short page (h=3000 twips = 150pt, top/bottom margins 720 twips = 36pt -> 78pt printable).
    // P0 on page 1 has space_before=24pt (480 twips); filler paragraphs push P_overflow (space_before=24pt) to page 2 top.
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:spacing w:before="480" w:after="0"/></w:pPr><w:r><w:t>Page one title</w:t></w:r></w:p>
                <w:p><w:pPr><w:spacing w:before="0" w:after="400"/></w:pPr><w:r><w:t>Filler line</w:t></w:r></w:p>
                <w:p><w:pPr><w:spacing w:before="480" w:after="0"/></w:pPr><w:r><w:t>Page two overflow</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="3000"/><w:pgMar w:top="720" w:right="1440" w:bottom="720" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout =
        crate::layout_document_full(&pkg, &measurer, None, &crate::LayoutOptions::default())
            .expect("page 1 space_before layout");
    assert_eq!(layout.pages.len(), 2);
    let p0 = collect_paragraphs(&layout, 0)[0];
    assert!(
        (p0.space_before_collapsed_pt - 24.0).abs() < 0.1,
        "page 1 first paragraph must apply space_before=24pt, got {}",
        p0.space_before_collapsed_pt
    );
    assert!(
        (p0.rect.y0 - (36.0 + 24.0)).abs() < 0.5,
        "page 1 first paragraph must start at top_margin + 24pt = 60pt, got {}",
        p0.rect.y0
    );
    let p_overflow = collect_paragraphs(&layout, 1)[0];
    assert!(
        p_overflow.space_before_collapsed_pt.abs() < 0.01,
        "natural overflow paragraph at page 2 top must suppress space_before, got {}",
        p_overflow.space_before_collapsed_pt
    );
}
