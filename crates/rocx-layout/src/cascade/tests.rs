use rocx_contracts::NodeId;
use rocx_store::{NodeKind, OoxmlAttribute, OoxmlElement, PrefixTag, WML_NS, XmlNamespace};

use super::{
    HighlightColor, LineSpacingRule, ParagraphAlignment, StyleCascade, TableCellStyleContext,
    TableLookFlags, UnderlineStyle, VerticalAlign, clamp_pt, clamp_signed_pt, on_off_str,
    parse_twips_measure,
};
use crate::compat::CompatibilityProfile;
use crate::tests::build_test_pkg;
use crate::theme::{RgbColor, ThemeCatalog};

#[test]
fn style_cascade_handles_cycles_toggle_xor_links_and_missing_styles() {
    let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:docDefaults>
                    <w:rPrDefault><w:rPr><w:rFonts w:ascii="Georgia"/><w:sz w:val="22"/><w:i/></w:rPr></w:rPrDefault>
                    <w:pPrDefault><w:pPr><w:spacing w:after="160" w:line="276" w:lineRule="auto"/></w:pPr></w:pPrDefault>
                </w:docDefaults>
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:name w:val="Normal"/>
                </w:style>
                <w:style w:type="paragraph" w:styleId="ToggleChild">
                    <w:basedOn w:val="Normal"/>
                    <w:rPr><w:b/><w:i/><w:caps/><w:strike/><w:color w:val="123456"/><w:highlight w:val="yellow"/><w:u w:val="double"/><w:vertAlign w:val="superscript"/></w:rPr>
                    <w:pPr><w:jc w:val="both"/><w:spacing w:line="240" w:lineRule="exact"/><w:numPr><w:numId w:val="9"/></w:numPr></w:pPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="CycleA"><w:basedOn w:val="CycleB"/><w:rPr><w:sz w:val="30"/></w:rPr></w:style>
                <w:style w:type="paragraph" w:styleId="CycleB"><w:basedOn w:val="CycleA"/></w:style>
                <w:style w:type="character" w:styleId="NoBoldChar"><w:rPr><w:b/><w:smallCaps/><w:vanish/></w:rPr></w:style>
                <w:style w:type="table" w:styleId="Tbl">
                    <w:tblStylePr w:type="firstRow"><w:rPr><w:color w:val="FFFFFF"/></w:rPr><w:pPr><w:jc w:val="center"/></w:pPr></w:tblStylePr>
                </w:style>
            </w:styles>"#
    );
    let settings =
        format!(r#"<w:settings xmlns:w="{WML_NS}"><w:defaultTabStop w:val="480"/></w:settings>"#);
    let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
    let theme = ThemeCatalog::from_package(&pkg);
    let compat = CompatibilityProfile::from_package(&pkg);
    let cascade = StyleCascade::from_package(&pkg, &theme, &compat);

    assert!((cascade.default_tab_stop_pt() - 24.0).abs() < 1e-6);
    assert_eq!(cascade.style_num_id("ToggleChild"), Some("9"));
    assert_eq!(cascade.style_num_id("CycleA"), None);

    let cyc = cascade.resolve_paragraph(Some("CycleA"), None, None);
    assert!((cyc.default_run_style.font_size_pt - 15.0).abs() < 1e-3);

    let missing = cascade.resolve_paragraph(Some("NoSuchStyle"), None, None);
    assert!(missing.default_run_style.is_italic());

    let child = cascade.resolve_paragraph(Some("ToggleChild"), None, None);
    assert!(child.default_run_style.is_bold());
    assert!(child.default_run_style.is_italic());
    assert!(child.default_run_style.is_caps());
    assert!(child.default_run_style.is_strike());
    assert_eq!(
        child.default_run_style.color,
        Some(RgbColor::new(0x12, 0x34, 0x56))
    );
    assert_eq!(child.default_run_style.highlight, HighlightColor::Yellow);
    assert_eq!(child.default_run_style.underline, UnderlineStyle::Double);
    assert_eq!(
        child.default_run_style.vertical_align,
        VerticalAlign::Superscript
    );
    assert_eq!(child.alignment, ParagraphAlignment::Both);
    assert_eq!(child.line_spacing.rule, LineSpacingRule::Exact);

    let run = cascade.resolve_run(&child.default_run_style, Some("NoBoldChar"), None);
    assert!(!run.is_bold());
    assert!(run.is_small_caps());
    assert!(run.is_vanish());

    let tbl_look = TableLookFlags::from_element(&OoxmlElement {
        id: NodeId(1),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::W,
        namespace: XmlNamespace::Wml,
        local_name: std::sync::Arc::from("tblLook"),
        meta: None,
        attributes: Box::new([OoxmlAttribute {
            namespace: XmlNamespace::Wml,
            local_name: std::sync::Arc::from("val"),
            prefix: None,
            value: Box::from("0620"),
        }]),
        children: Box::new([]),
    });
    assert!(tbl_look.first_row && tbl_look.no_h_band && tbl_look.no_v_band);
    let cell_p = cascade.resolve_paragraph(
        None,
        None,
        Some(&TableCellStyleContext {
            table_style_id: Some("Tbl"),
            tbl_look,
            row_index: 0,
            row_count: 2,
            col_index: 0,
            col_count: 1,
        }),
    );
    assert_eq!(cell_p.alignment, ParagraphAlignment::Center);
}

#[test]
fn scalar_helpers_handle_bounds_and_flags() {
    assert!(on_off_str("1"));
    assert!(!on_off_str("0"));
    assert_eq!(parse_twips_measure(" 720 "), Some(720));
    assert_eq!(parse_twips_measure("10803.999999999998"), Some(10804));
    assert_eq!(parse_twips_measure("-108.0"), Some(-108));
    assert_eq!(parse_twips_measure("12.5pt"), Some(250));
    assert_eq!(parse_twips_measure("NaN"), None);
    assert_eq!(parse_twips_measure("inf"), None);
    assert_eq!(parse_twips_measure("99999999999999"), None);
    assert_eq!(parse_twips_measure("bad"), None);
    assert!(clamp_pt(-5.0) >= 0.0);
    assert!(clamp_signed_pt(100_000.0) <= 5000.0);
}

#[test]
fn resolve_document_main_language_follows_priority_chain() {
    use super::{build_language_short_badges, normalize_bcp47_tag, resolve_document_main_language};
    use crate::tests::build_test_pkg_extra;

    let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);

    // 1. docDefaults wins over Normal.
    let styles_defaults = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:docDefaults><w:rPrDefault><w:rPr><w:lang w:val="pt_br"/></w:rPr></w:rPrDefault></w:docDefaults>
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:lang w:val="de-DE"/></w:rPr></w:style>
            </w:styles>"#
    );
    let pkg = build_test_pkg(&doc, &styles_defaults, &settings, None, None);
    assert_eq!(resolve_document_main_language(&pkg), "pt-BR");

    // 2. Default paragraph style wins when docDefaults lacks w:lang.
    let styles_normal = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:docDefaults><w:rPrDefault><w:rPr/></w:rPrDefault></w:docDefaults>
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:lang w:val="fr-FR"/></w:rPr></w:style>
            </w:styles>"#
    );
    let pkg = build_test_pkg(&doc, &styles_normal, &settings, None, None);
    assert_eq!(resolve_document_main_language(&pkg), "fr-FR");

    // 3. Fallback to en-US when neither styles nor core.xml specifies a language.
    let styles_empty = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let pkg_empty = build_test_pkg(&doc, &styles_empty, &settings, None, None);
    assert_eq!(resolve_document_main_language(&pkg_empty), "en-US");

    // 4. core.xml dc:language used when styles have no w:lang.
    let core_xml = format!(
        r#"<cp:coreProperties xmlns:cp="{}" xmlns:dc="{}"><dc:language>es-ES</dc:language></cp:coreProperties>"#,
        rocx_store::CP_NS,
        rocx_store::DC_NS
    );
    let pkg_core = build_test_pkg_extra(
        &doc,
        &styles_empty,
        &settings,
        None,
        None,
        &[crate::tests::ExtraTestPart {
            part_path: "docProps/core.xml",
            content_type: rocx_store::CONTENT_TYPE_CORE_PROPERTIES,
            rel_id: "rIdCore",
            rel_type: rocx_store::REL_TYPE_CORE_PROPERTIES,
            target: "../docProps/core.xml",
            xml: &core_xml,
        }],
    );
    assert_eq!(resolve_document_main_language(&pkg_core), "es-ES");
    assert_eq!(normalize_bcp47_tag("zh_Hans_cn"), "zh-CN");

    // Short badges & collision disambiguation.
    let badges = build_language_short_badges(&[
        "pt-BR".to_owned(),
        "de".to_owned(),
        "fr-CH".to_owned(),
        "de-CH".to_owned(),
    ]);
    assert_eq!(badges.get("pt-BR").map(String::as_str), Some("BR"));
    assert_eq!(badges.get("de").map(String::as_str), Some("DE"));
    assert_eq!(badges.get("fr-CH").map(String::as_str), Some("FR-CH"));
    assert_eq!(badges.get("de-CH").map(String::as_str), Some("DE-CH"));
}

#[test]
fn unresolved_bidi_theme_in_latin_slot_falls_back_to_times_new_roman() {
    let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="MinorBidi">
                    <w:rPr><w:rFonts w:asciiTheme="minorBidi" w:hAnsiTheme="minorBidi"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="MajorBidi">
                    <w:rPr><w:rFonts w:asciiTheme="majorBidi" w:hAnsiTheme="majorBidi"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="ExplicitAscii">
                    <w:rPr><w:rFonts w:asciiTheme="minorBidi" w:ascii="Verdana" w:hAnsi="Verdana"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="MinorHAnsi">
                    <w:rPr><w:rFonts w:asciiTheme="minorHAnsi" w:hAnsiTheme="minorHAnsi"/></w:rPr>
                </w:style>
            </w:styles>"#
    );
    let empty_cs_theme = format!(
        r#"<a:theme xmlns:a="{DML_NS}" name="Office Theme">
                <a:themeElements>
                    <a:fontScheme name="Office">
                        <a:majorFont><a:latin typeface=""/><a:ea typeface=""/><a:cs typeface=""/></a:majorFont>
                        <a:minorFont><a:latin typeface=""/><a:ea typeface=""/><a:cs typeface=""/><a:font script="Arab" typeface="Arial"/></a:minorFont>
                    </a:fontScheme>
                </a:themeElements>
            </a:theme>"#,
        DML_NS = rocx_store::DRAWINGML_NS
    );

    // 1. Unresolved minorBidi / majorBidi with w:bidi="x-none" falls back to Times New Roman;
    // explicit ascii wins; unresolved non-bidi minorHAnsi still clears to None.
    let settings_xnone = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:themeFontLang w:val="en-US" w:bidi="x-none"/></w:settings>"#
    );
    let pkg_unres = build_test_pkg(&doc, &styles, &settings_xnone, Some(&empty_cs_theme), None);
    let cas_unres = StyleCascade::from_package(
        &pkg_unres,
        &ThemeCatalog::from_package(&pkg_unres),
        &CompatibilityProfile::from_package(&pkg_unres),
    );
    assert_eq!(
        cas_unres
            .resolve_paragraph(Some("MinorBidi"), None, None)
            .default_run_style
            .font_family
            .as_deref(),
        Some("Times New Roman")
    );
    assert_eq!(
        cas_unres
            .resolve_paragraph(Some("MajorBidi"), None, None)
            .default_run_style
            .font_family
            .as_deref(),
        Some("Times New Roman")
    );
    assert_eq!(
        cas_unres
            .resolve_paragraph(Some("ExplicitAscii"), None, None)
            .default_run_style
            .font_family
            .as_deref(),
        Some("Verdana")
    );
    assert_eq!(
        cas_unres
            .resolve_paragraph(Some("MinorHAnsi"), None, None)
            .default_run_style
            .font_family
            .as_deref(),
        None
    );

    // 2. Resolved minorBidi via themeFontLang w:bidi="ar-SA" uses the supplemental font ("Arial").
    let settings_ar = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:themeFontLang w:val="en-US" w:bidi="ar-SA"/></w:settings>"#
    );
    let pkg_res = build_test_pkg(&doc, &styles, &settings_ar, Some(&empty_cs_theme), None);
    let cas_res = StyleCascade::from_package(
        &pkg_res,
        &ThemeCatalog::from_package(&pkg_res),
        &CompatibilityProfile::from_package(&pkg_res),
    );
    assert_eq!(
        cas_res
            .resolve_paragraph(Some("MinorBidi"), None, None)
            .default_run_style
            .font_family
            .as_deref(),
        Some("Arial")
    );
}

#[test]
fn text_alignment_aligns_mixed_font_size_runs_vertically() {
    use crate::line_break::{LayoutOptions, layout_document_full};
    use crate::model::BlockBox;
    use crate::tests::bundled_measurer;

    let mk_para = |align: &str| {
        format!(
            r#"<w:p><w:pPr><w:textAlignment w:val="{align}"/></w:pPr>
                    <w:r><w:rPr><w:sz w:val="56"/></w:rPr><w:t>Big</w:t></w:r>
                    <w:r><w:rPr><w:sz w:val="20"/></w:rPr><w:t>small</w:t></w:r>
                </w:p>"#
        )
    };
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                {}
                {}
                {}
                {}
                {}
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#,
        mk_para("auto"),
        mk_para("baseline"),
        mk_para("top"),
        mk_para("center"),
        mk_para("bottom"),
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let blocks = &layout.pages[0].columns[0].blocks;
    assert_eq!(blocks.len(), 5);

    let line_runs = |idx: usize| match &blocks[idx] {
        BlockBox::Paragraph(p) => (&p.lines[0], &p.lines[0].runs),
        _ => panic!("expected paragraph"),
    };

    // auto and baseline keep identical baselines for big and small runs.
    let (_, r_auto) = line_runs(0);
    let (_, r_base) = line_runs(1);
    assert!((r_auto[0].baseline_y_pt - r_auto[1].baseline_y_pt).abs() < 0.01);
    assert!((r_base[0].baseline_y_pt - r_base[1].baseline_y_pt).abs() < 0.01);

    // top: top of small run's ascent equals top of big run's ascent.
    let (l_top, r_top) = line_runs(2);
    assert!(
        ((r_top[0].baseline_y_pt - r_top[0].ascent_pt)
            - (r_top[1].baseline_y_pt - r_top[1].ascent_pt))
            .abs()
            < 0.1
    );
    assert!(r_top[1].baseline_y_pt < l_top.baseline_y_pt);

    // center: midpoint of small run equals midpoint of line box.
    let (l_ctr, r_ctr) = line_runs(3);
    let line_mid = l_ctr.baseline_y_pt + (l_ctr.descent_pt - l_ctr.ascent_pt) * 0.5;
    let small_mid = r_ctr[1].baseline_y_pt + (r_ctr[1].descent_pt - r_ctr[1].ascent_pt) * 0.5;
    assert!((line_mid - small_mid).abs() < 0.1);

    // bottom: bottom of small run's descent equals bottom of big run's descent.
    let (l_bot, r_bot) = line_runs(4);
    assert!(
        ((l_bot.baseline_y_pt + l_bot.descent_pt) - (r_bot[1].baseline_y_pt + r_bot[1].descent_pt))
            .abs()
            < 0.1
    );
    assert!(r_bot[1].baseline_y_pt > l_bot.baseline_y_pt);
}

#[test]
fn ea_paragraph_run_indents_and_kinsoku_settings_parse_and_cascade() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:pPr><w:ind w:leftChars="200" w:firstLineChars="150"/></w:pPr>
                    <w:rPr><w:sz w:val="24"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="TwipsChild">
                    <w:basedOn w:val="Normal"/>
                    <w:pPr><w:ind w:left="720"/><w:topLinePunct/><w:adjustRightInd w:val="0"/></w:pPr>
                    <w:rPr><w:snapToGrid w:val="0"/></w:rPr>
                </w:style>
            </w:styles>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Base</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="TwipsChild"/></w:pPr><w:r><w:t>Child</w:t></w:r></w:p>
                <w:p><w:pPr><w:ind w:start="360" w:startChars="250" w:endChars="100" w:hangingChars="150"/></w:pPr><w:r><w:t>Override</w:t></w:r></w:p>
            </w:body></w:document>"#
    );
    let empty_settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let custom_settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}">
                <w:themeFontLang w:val="en-US" w:eastAsia="ja-JP"/>
                <w:noLineBreaksBefore w:lang="ja-JP" w:val="。、★"/>
                <w:noLineBreaksAfter w:lang="ja-JP" w:val="「☆"/>
            </w:settings>"#
    );

    let pkg_empty = build_test_pkg(&doc, &styles, &empty_settings, None, None);
    let pkg_custom = build_test_pkg(&doc, &styles, &custom_settings, None, None);
    let theme = ThemeCatalog::default();
    let compat_empty = CompatibilityProfile::from_package(&pkg_empty);
    let compat_custom = CompatibilityProfile::from_package(&pkg_custom);
    let c_empty = StyleCascade::from_package(&pkg_empty, &theme, &compat_empty);
    let c_custom = StyleCascade::from_package(&pkg_custom, &theme, &compat_custom);

    assert_ne!(c_empty.cache_token(), c_custom.cache_token());
    assert_eq!(c_custom.default_east_asia_lang(), Some("ja-JP"));
    assert!((c_custom.default_ea_font_size_pt() - 12.0).abs() < 1e-6);
    assert_eq!(
        c_custom
            .kinsoku_settings()
            .start_forbidden_override(super::CjkLocale::JaJp, Some("ja-JP")),
        Some("。、★")
    );
    assert_eq!(
        c_custom
            .kinsoku_settings()
            .end_forbidden_override(super::CjkLocale::JaJp, Some("ja-JP")),
        Some("「☆")
    );

    let p_normal = c_custom.resolve_paragraph(Some("Normal"), None, None);
    assert!(!p_normal.top_line_punct());
    assert!(p_normal.adjust_right_ind());
    assert!(p_normal.default_run_style.snap_to_grid());
    assert!((p_normal.indent_left_pt - 24.0).abs() < 1e-6);
    assert!((p_normal.indent_first_line_pt - 18.0).abs() < 1e-6);

    // Child overriding with twips `left="720"` clears inherited `leftChars="200"` while keeping `firstLineChars="150"`.
    let p_child = c_custom.resolve_paragraph(Some("TwipsChild"), None, None);
    assert!(p_child.top_line_punct());
    assert!(!p_child.adjust_right_ind());
    assert!(!p_child.default_run_style.snap_to_grid());
    assert!((p_child.indent_left_pt - 36.0).abs() < 1e-6);
    assert!((p_child.indent_first_line_pt - 18.0).abs() < 1e-6);

    // Paragraph with startChars overriding start twips and hangingChars overriding inherited firstLineChars.
    let main_part = pkg_custom.main_part();
    let root = main_part.root.as_ref();
    let body = crate::line_break::find_body_element(root).expect("body");
    let p3 = body
        .children
        .iter()
        .filter_map(rocx_store::OoxmlNode::as_element)
        .nth(2)
        .expect("p3");
    let p3_pr = crate::cascade::find_wml_child(p3, "pPr");
    let mut p_override = c_custom.resolve_paragraph(None, p3_pr, None);
    assert!((p_override.indent_left_pt - 30.0).abs() < 1e-6);
    assert!((p_override.indent_right_pt - 12.0).abs() < 1e-6);
    assert!((p_override.indent_hanging_pt - 18.0).abs() < 1e-6);
    assert!((p_override.indent_first_line_pt - 0.0).abs() < 1e-6);

    // Re-applying with a section char_unit of 14.0 pt scales all char-unit indents cleanly.
    p_override.apply_char_unit_indents(14.0);
    assert!((p_override.indent_left_pt - 35.0).abs() < 1e-6);
    assert!((p_override.indent_right_pt - 14.0).abs() < 1e-6);
    assert!((p_override.indent_hanging_pt - 21.0).abs() < 1e-6);
}

#[test]
fn strict_first_and_last_chars_coexists_with_custom_kinsoku_overrides() {
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let strict_settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}">
                <w:strictFirstAndLastChars/>
                <w:noLineBreaksBefore w:lang="ja-JP" w:val="。、★"/>
                <w:noLineBreaksAfter w:lang="ja-JP" w:val="「☆"/>
            </w:settings>"#
    );
    let pkg_strict = build_test_pkg(&doc, &styles, &strict_settings, None, None);
    let compat = CompatibilityProfile::from_package(&pkg_strict);
    let c_strict = StyleCascade::from_package(&pkg_strict, &ThemeCatalog::default(), &compat);
    assert!(c_strict.kinsoku_settings().strict_first_and_last_chars);
    assert_eq!(
        c_strict
            .kinsoku_settings()
            .start_forbidden_override(super::CjkLocale::JaJp, Some("ja-JP")),
        Some("。、★")
    );
    assert_eq!(
        c_strict
            .kinsoku_settings()
            .end_forbidden_override(super::CjkLocale::JaJp, Some("ja-JP")),
        Some("「☆")
    );
}

#[test]
fn style_redact_flag_cascades_overrides_and_populates_paragraph_box() {
    use crate::line_break::{LayoutOptions, layout_document_full};
    use crate::model::BlockBox;
    use crate::tests::{ExtraTestPart, build_test_pkg_extra, bundled_measurer};

    let rocx_ns = rocx_store::ROCX_EXT_NS;
    let mc_ns = rocx_store::MC_NS;
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let styles_with_redact = format!(
        r#"<w:styles xmlns:w="{WML_NS}" xmlns:mc="{mc_ns}" xmlns:rocx="{rocx_ns}" mc:Ignorable="rocx">
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
            </w:style>
            <w:style w:type="paragraph" w:styleId="Secret">
                <w:name w:val="Secret"/>
                <w:basedOn w:val="Normal"/>
                <w:pPr><rocx:redact/></w:pPr>
            </w:style>
            <w:style w:type="paragraph" w:styleId="SecretChild">
                <w:name w:val="Secret Child"/>
                <w:basedOn w:val="Secret"/>
            </w:style>
            <w:style w:type="paragraph" w:styleId="SecretOverride">
                <w:name w:val="Secret Override"/>
                <w:basedOn w:val="Secret"/>
                <w:pPr><rocx:redact rocx:val="0"/></w:pPr>
            </w:style>
        </w:styles>"#
    );
    let styles_without_redact = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
            </w:style>
            <w:style w:type="paragraph" w:styleId="Secret">
                <w:name w:val="Secret"/>
                <w:basedOn w:val="Normal"/>
            </w:style>
        </w:styles>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{r_ns}">
            <w:body>
                <w:p><w:r><w:t>Public</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Secret"/></w:pPr><w:r><w:t>Top secret</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="SecretChild"/></w:pPr><w:r><w:t>Inherited</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="SecretOverride"/></w:pPr><w:r><w:t>Visible again</w:t></w:r></w:p>
                <w:tbl>
                    <w:tblPr/><w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid>
                    <w:tr><w:tc><w:p><w:pPr><w:pStyle w:val="Secret"/></w:pPr><w:r><w:t>Cell secret</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
                <w:p><w:r><w:t>Footnote ref</w:t></w:r><w:r><w:footnoteReference w:id="1"/></w:r></w:p>
                <w:sectPr>
                    <w:headerReference w:type="default" r:id="rIdHdr"/>
                    <w:pgSz w:w="12240" w:h="15840"/>
                    <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                </w:sectPr>
            </w:body>
        </w:document>"#,
        r_ns = rocx_store::RELS_NS
    );
    let hdr_xml = format!(
        r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:pPr><w:pStyle w:val="Secret"/></w:pPr><w:r><w:t>Header secret</w:t></w:r></w:p></w:hdr>"#
    );
    let fn_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:id="1"><w:p><w:pPr><w:pStyle w:val="Secret"/></w:pPr><w:r><w:t>Footnote secret</w:t></w:r></w:p></w:footnote></w:footnotes>"#
    );

    let pkg_on = build_test_pkg_extra(
        &doc,
        &styles_with_redact,
        &settings,
        None,
        None,
        &[
            ExtraTestPart {
                part_path: "word/header1.xml",
                content_type: rocx_store::CONTENT_TYPE_HEADER,
                rel_id: "rIdHdr",
                rel_type: rocx_store::REL_TYPE_HEADER,
                target: "header1.xml",
                xml: &hdr_xml,
            },
            ExtraTestPart {
                part_path: "word/footnotes.xml",
                content_type: rocx_store::CONTENT_TYPE_FOOTNOTES,
                rel_id: "rIdFn",
                rel_type: rocx_store::REL_TYPE_FOOTNOTES,
                target: "footnotes.xml",
                xml: &fn_xml,
            },
        ],
    );
    let pkg_off = build_test_pkg(&doc, &styles_without_redact, &settings, None, None);

    let theme = ThemeCatalog::default();
    let compat = CompatibilityProfile::from_package(&pkg_on);
    let cas_on = StyleCascade::from_package(&pkg_on, &theme, &compat);
    let cas_off = StyleCascade::from_package(&pkg_off, &theme, &compat);

    assert_ne!(cas_on.cache_token(), cas_off.cache_token());
    assert!(
        !cas_on
            .resolve_paragraph(Some("Normal"), None, None)
            .redacted()
    );
    assert!(
        cas_on
            .resolve_paragraph(Some("Secret"), None, None)
            .redacted()
    );
    assert!(
        cas_on
            .resolve_paragraph(Some("SecretChild"), None, None)
            .redacted()
    );
    assert!(
        !cas_on
            .resolve_paragraph(Some("SecretOverride"), None, None)
            .redacted()
    );

    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg_on, &measurer, None, &LayoutOptions::default()).expect("layout");
    let page = &layout.pages[0];
    let blocks = &page.columns[0].blocks;

    let is_redacted = |b: &BlockBox| match b {
        BlockBox::Paragraph(p) => p.redacted,
        _ => panic!("expected paragraph block"),
    };
    assert!(!is_redacted(&blocks[0]));
    assert!(is_redacted(&blocks[1]));
    assert!(is_redacted(&blocks[2]));
    assert!(!is_redacted(&blocks[3]));

    match &blocks[4] {
        BlockBox::Table(tbl) => match &tbl.rows[0].cells[0].blocks[0] {
            BlockBox::Paragraph(p) => {
                assert!(p.redacted, "table cell paragraph should be redacted")
            }
            _ => panic!("expected table cell paragraph"),
        },
        _ => panic!("expected table block"),
    }

    let hdr_redacted = page
        .headers
        .iter()
        .flat_map(|hf| hf.blocks.iter())
        .any(|b| matches!(b, BlockBox::Paragraph(p) if p.redacted));
    assert!(hdr_redacted, "header paragraph should be redacted");

    let fn_redacted = page
        .footnotes
        .iter()
        .any(|b| matches!(b, BlockBox::Paragraph(p) if p.redacted));
    assert!(fn_redacted, "footnote paragraph should be redacted");
}
