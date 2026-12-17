use super::*;
use crate::cascade::StyleCascade;
use crate::{
    BlockBox, CompatibilityProfile, InlineSpacerKind, LayoutOptions, layout_document_full,
};
use rocx_contracts::PartId;
use rocx_store::{DRAWINGML_NS, W14_NS, WML_NS, WPS_NS};

fn parse_doc_first_child_named(xml: &str, local: &str) -> OoxmlElement {
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = crate::tests::build_test_pkg(xml, &styles, &settings, None, None);
    let part = pkg
        .part(&PartId::new("word/document.xml").expect("part id"))
        .expect("document part");
    find_descendant(&part.root, local)
        .expect("target element")
        .clone()
}

fn find_descendant<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    if el.local_name.as_ref() == local {
        return Some(el);
    }
    for ch in &el.children {
        if let Some(ce) = ch.as_element()
            && let Some(found) = find_descendant(ce, local)
        {
            return Some(found);
        }
    }
    None
}

#[test]
fn parses_all_seven_w14_effects_and_theme_transforms() {
    let theme_xml = format!(
        r#"<a:theme xmlns:a="{DRAWINGML_NS}" name="Test">
                <a:themeElements>
                    <a:clrScheme name="Test">
                        <a:dk1><a:srgbClr val="000000"/></a:dk1>
                        <a:lt1><a:srgbClr val="FFFFFF"/></a:lt1>
                        <a:dk2><a:srgbClr val="1F497D"/></a:dk2>
                        <a:lt2><a:srgbClr val="EEECE1"/></a:lt2>
                        <a:accent1><a:srgbClr val="4472C4"/></a:accent1>
                        <a:accent2><a:srgbClr val="ED7D31"/></a:accent2>
                        <a:accent3><a:srgbClr val="A5A5A5"/></a:accent3>
                        <a:accent4><a:srgbClr val="FFC000"/></a:accent4>
                        <a:accent5><a:srgbClr val="5B9BD5"/></a:accent5>
                        <a:accent6><a:srgbClr val="70AD47"/></a:accent6>
                        <a:hlink><a:srgbClr val="0563C1"/></a:hlink>
                        <a:folHlink><a:srgbClr val="954F72"/></a:folHlink>
                    </a:clrScheme>
                    <a:fontScheme name="Office"><a:majorFont><a:latin typeface="Calibri"/></a:majorFont><a:minorFont><a:latin typeface="Calibri"/></a:minorFont></a:fontScheme>
                    <a:fmtScheme name="Office"/>
                </a:themeElements>
            </a:theme>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}"><w:body><w:p><w:r><w:rPr>
                <w14:glow w14:rad="101600">
                    <w14:schemeClr w14:val="accent1">
                        <w14:alpha w14:val="60000"/>
                        <w14:lumMod w14:val="75000"/>
                        <w14:lumOff w14:val="25000"/>
                    </w14:schemeClr>
                </w14:glow>
                <w14:shadow w14:blurRad="50800" w14:dist="38100" w14:dir="2700000"
                            w14:sx="90000" w14:sy="85000" w14:kx="600000" w14:ky="-300000" w14:algn="tl">
                    <w14:srgbClr w14:val="112233"><w14:alpha w14:val="50000"/></w14:srgbClr>
                </w14:shadow>
                <w14:reflection w14:blurRad="12700" w14:stA="80000" w14:stPos="10000"
                                w14:endA="5000" w14:endPos="90000" w14:dist="25400"
                                w14:dir="5400000" w14:fadeDir="5400000" w14:sx="100000" w14:sy="-100000"
                                w14:algn="bl"/>
                <w14:textOutline w14:w="19050" w14:cap="rnd" w14:cmpd="dbl" w14:algn="ctr">
                    <w14:gradFill>
                        <w14:gsLst>
                            <w14:gs w14:pos="0"><w14:srgbClr w14:val="FF0000"/></w14:gs>
                            <w14:gs w14:pos="100000"><w14:srgbClr w14:val="0000FF"><w14:alpha w14:val="50%"/></w14:srgbClr></w14:gs>
                        </w14:gsLst>
                        <w14:lin w14:ang="5400000" w14:scaled="1"/>
                    </w14:gradFill>
                    <w14:prstDash w14:val="dashDot"/>
                    <w14:miter w14:lim="800000"/>
                </w14:textOutline>
                <w14:textFill>
                    <w14:gradFill>
                        <w14:gsLst>
                            <w14:gs w14:pos="0"><w14:srgbClr w14:val="00FF00"/></w14:gs>
                            <w14:gs w14:pos="100000"><w14:srgbClr w14:val="FFFF00"/></w14:gs>
                        </w14:gsLst>
                        <w14:path w14:path="circle"><w14:fillToRect w14:l="25000" w14:t="25000" w14:r="25000" w14:b="25000"/></w14:path>
                    </w14:gradFill>
                </w14:textFill>
                <w14:scene3d>
                    <w14:camera w14:prst="isometricTopUp">
                        <w14:rot w14:lat="1200000" w14:lon="2400000" w14:rev="0"/>
                    </w14:camera>
                    <w14:lightRig w14:rig="contrasting" w14:dir="tr"/>
                </w14:scene3d>
                <w14:props3d w14:extrusionH="127000" w14:contourW="12700" w14:z="25400" w14:prstMaterial="metal">
                    <w14:bevelT w14:w="38100" w14:h="25400" w14:prst="angle"/>
                    <w14:bevelB w14:w="12700" w14:h="12700" w14:prst="circle"/>
                    <w14:extrusionClr><w14:srgbClr w14:val="404040"/></w14:extrusionClr>
                    <w14:contourClr><w14:srgbClr w14:val="AABBCC"/></w14:contourClr>
                </w14:props3d>
            </w:rPr><w:t>X</w:t></w:r></w:p></w:body></w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = crate::tests::build_test_pkg(&doc_xml, &styles, &settings, Some(&theme_xml), None);
    let theme = ThemeCatalog::from_package(&pkg);
    let doc_part = pkg
        .part(&PartId::new("word/document.xml").expect("part id"))
        .expect("doc");
    let rpr = find_descendant(&doc_part.root, "rPr").expect("rPr");
    let fx = parse_w14_text_effects(rpr, &theme).expect("parsed w14 effects");
    assert_parsed_w14_glow_shadow_refl(&fx);
    assert_parsed_w14_outline_fill_3d(&fx);
}

fn assert_parsed_w14_glow_shadow_refl(fx: &TextEffectsSpec) {
    let glow = fx.glow.expect("glow");
    assert!((glow.radius_pt - 8.0).abs() < 1e-3);
    assert!((glow.alpha - 0.6).abs() < 1e-3);
    assert_ne!(glow.color, RgbColor::new(0x44, 0x72, 0xC4));

    let sh = fx.shadow.expect("shadow");
    assert!((sh.blur_radius_pt - 4.0).abs() < 1e-3);
    assert!((sh.dist_pt - 3.0).abs() < 1e-3);
    assert!((sh.dir_deg - 45.0).abs() < 1e-3);
    assert_eq!(sh.align, EffectRectAlign::TopLeft);
    assert_eq!(sh.color, RgbColor::new(0x11, 0x22, 0x33));

    let refl = fx.reflection.expect("reflection");
    assert!((refl.start_alpha - 0.8).abs() < 1e-3);
    assert!((refl.sy + 1.0).abs() < 1e-3);
    assert_eq!(refl.align, EffectRectAlign::BottomLeft);
}

fn assert_parsed_w14_outline_fill_3d(fx: &TextEffectsSpec) {
    let outline = fx.text_outline.as_ref().expect("textOutline");
    assert!((outline.width_pt - 1.5).abs() < 1e-3);
    assert_eq!(outline.cap, TextOutlineCap::Round);
    assert_eq!(outline.compound, TextOutlineCompound::Double);
    assert_eq!(outline.dash, TextOutlineDash::DashDot);
    assert!(matches!(outline.join, TextOutlineJoin::Miter { limit } if (limit - 8.0).abs() < 1e-3));
    assert!(
        matches!(outline.fill, TextOutlineFill::LinearGradient { ref stops, .. } if stops.len() == 2)
    );

    assert!(matches!(
        fx.text_fill,
        Some(TextFillEffect::RadialGradient { center_x, center_y, ref stops })
            if (center_x - 0.5).abs() < 1e-3 && (center_y - 0.5).abs() < 1e-3 && stops.len() == 2
    ));

    let sc = fx.scene_3d.expect("scene3d");
    assert_eq!(sc.camera_preset, CameraPreset3d::IsometricTopUp);
    assert_eq!(sc.light_rig, LightRig3d::Contrasting);
    assert_eq!(sc.light_dir, EffectRectAlign::TopRight);

    let p3 = fx.props_3d.expect("props3d");
    assert!((p3.extrusion_h_pt - 10.0).abs() < 1e-3);
    assert!((p3.contour_w_pt - 1.0).abs() < 1e-3);
    assert_eq!(p3.material, MaterialPreset3d::Metal);
    assert_eq!(p3.bevel_top.expect("bevelT").preset, BevelPreset3d::Angle);
    assert_eq!(
        p3.extrusion_color,
        Some((RgbColor::new(0x40, 0x40, 0x40), 1.0))
    );
    assert_eq!(
        p3.contour_color,
        Some((RgbColor::new(0xAA, 0xBB, 0xCC), 1.0))
    );
}

#[test]
fn hostile_w14_values_and_excess_stops_are_bounded() {
    let mut stops_xml = String::new();
    for i in 0..48 {
        stops_xml.push_str(&format!(
            r#"<w14:gs w14:pos="{}"><w14:srgbClr w14:val="FF0000"/></w14:gs>"#,
            i * 2000
        ));
    }
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}"><w:body><w:p><w:r><w:rPr>
                <w14:glow w14:rad="99999999999"><w14:srgbClr w14:val="123456"><w14:alpha w14:val="999999"/></w14:srgbClr></w14:glow>
                <w14:textOutline w14:w="999999999">
                    <w14:gradFill><w14:gsLst>{stops_xml}</w14:gsLst><w14:lin w14:ang="5400000"/></w14:gradFill>
                </w14:textOutline>
                <w14:props3d w14:extrusionH="-50000" w14:contourW="999999999"/>
            </w:rPr><w:t>X</w:t></w:r></w:p></w:body></w:document>"#
    );
    let rpr = parse_doc_first_child_named(&doc_xml, "rPr");
    let fx = parse_w14_text_effects(&rpr, &ThemeCatalog::default()).expect("bounded parse");
    let glow = fx.glow.expect("glow");
    assert!((glow.radius_pt - MAX_EFFECT_RADIUS_PT).abs() < 1e-4);
    assert!((glow.alpha - 1.0).abs() < 1e-4);
    let outline = fx.text_outline.expect("outline");
    assert!((outline.width_pt - MAX_EFFECT_OUTLINE_PT).abs() < 1e-4);
    match outline.fill {
        TextOutlineFill::LinearGradient { stops, .. } => {
            assert_eq!(stops.len(), MAX_GRADIENT_STOPS)
        }
        other => panic!("expected linear gradient, got {other:?}"),
    }
    let p3 = fx.props_3d.expect("props3d");
    assert_eq!(p3.extrusion_h_pt, 0.0);
    assert!((p3.contour_w_pt - MAX_EFFECT_CONTOUR_PT).abs() < 1e-4);
}

#[test]
fn parses_all_37_wordart_presets_and_bounded_av_lst() {
    let tokens = [
        ("textNoShape", None),
        ("textPlain", None),
        ("textArchUp", Some(TextWarpPreset::ArchUp)),
        ("textArchDown", Some(TextWarpPreset::ArchDown)),
        ("textArchUpPour", Some(TextWarpPreset::ArchUpPour)),
        ("textArchDownPour", Some(TextWarpPreset::ArchDownPour)),
        ("textCircle", Some(TextWarpPreset::Circle)),
        ("textCirclePour", Some(TextWarpPreset::CirclePour)),
        ("textButton", Some(TextWarpPreset::Button)),
        ("textButtonPour", Some(TextWarpPreset::ButtonPour)),
        ("textCurveUp", Some(TextWarpPreset::CurveUp)),
        ("textCurveDown", Some(TextWarpPreset::CurveDown)),
        ("textCanUp", Some(TextWarpPreset::CanUp)),
        ("textCanDown", Some(TextWarpPreset::CanDown)),
        ("textWave1", Some(TextWarpPreset::Wave1)),
        ("textWave2", Some(TextWarpPreset::Wave2)),
        ("textWave4", Some(TextWarpPreset::Wave4)),
        ("textDoubleWave1", Some(TextWarpPreset::DoubleWave1)),
        ("textInflate", Some(TextWarpPreset::Inflate)),
        ("textDeflate", Some(TextWarpPreset::Deflate)),
        ("textInflateBottom", Some(TextWarpPreset::InflateBottom)),
        ("textDeflateBottom", Some(TextWarpPreset::DeflateBottom)),
        ("textInflateTop", Some(TextWarpPreset::InflateTop)),
        ("textDeflateTop", Some(TextWarpPreset::DeflateTop)),
        ("textChevron", Some(TextWarpPreset::Chevron)),
        ("textChevronInverted", Some(TextWarpPreset::ChevronInverted)),
        ("textTriangle", Some(TextWarpPreset::Triangle)),
        (
            "textTriangleInverted",
            Some(TextWarpPreset::TriangleInverted),
        ),
        ("textSlantUp", Some(TextWarpPreset::SlantUp)),
        ("textSlantDown", Some(TextWarpPreset::SlantDown)),
        ("textCascadeUp", Some(TextWarpPreset::CascadeUp)),
        ("textCascadeDown", Some(TextWarpPreset::CascadeDown)),
        ("textFadeRight", Some(TextWarpPreset::FadeRight)),
        ("textFadeLeft", Some(TextWarpPreset::FadeLeft)),
        ("textFadeUp", Some(TextWarpPreset::FadeUp)),
        ("textFadeDown", Some(TextWarpPreset::FadeDown)),
        ("textStop", Some(TextWarpPreset::Stop)),
    ];
    assert_eq!(tokens.len(), 37);
    for (tok, expected) in tokens {
        let xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:a="{DRAWINGML_NS}"><w:body>
                    <a:bodyPr>
                        <a:prstTxWarp prst="{tok}">
                            <a:avLst>
                                <a:gd name="adj1" fmla="val 25000"/>
                                <a:gd name="adj2" fmla="val -10000"/>
                            </a:avLst>
                        </a:prstTxWarp>
                    </a:bodyPr>
                </w:body></w:document>"#
        );
        let el = parse_doc_first_child_named(&xml, "bodyPr");
        let parsed = parse_prst_tx_warp(&el);
        assert_eq!(parsed.as_ref().map(|w| w.preset), expected, "preset {tok}");
        if let Some(w) = parsed {
            assert_eq!(w.adj1, Some(25_000.0));
            assert_eq!(w.adj2, Some(-10_000.0));
        }
    }

    let hostile = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:a="{DRAWINGML_NS}"><w:body>
                <a:bodyPr>
                    <a:prstTxWarp prst="textWave1">
                        <a:avLst>
                            <a:gd name="adj1" fmla="val NaN"/>
                            <a:gd name="adj2" fmla="val 999999999999999"/>
                        </a:avLst>
                    </a:prstTxWarp>
                </a:bodyPr>
            </w:body></w:document>"#
    );
    let parsed =
        parse_prst_tx_warp(&parse_doc_first_child_named(&hostile, "bodyPr")).expect("hostile warp");
    assert_eq!(parsed.adj1, None);
    assert_eq!(parsed.adj2, Some(MAX_WARP_ADJ_MAGNITUDE));
}

#[test]
fn legacy_effects_and_w14_cascade_across_styles_tables_and_cache_token() {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}">
                <w:body>
                    <w:p>
                        <w:pPr><w:pStyle w:val="FancyPara"/></w:pPr>
                        <w:r><w:t>Inherited</w:t></w:r>
                        <w:r><w:rPr><w:outline w:val="0"/></w:rPr><w:t>DirectOff</w:t></w:r>
                        <w:r><w:rPr><w:rStyle w:val="GlowChar"/><w:color w:val="AA0000"/></w:rPr><w:t>CharColorClearsFill</w:t></w:r>
                    </w:p>
                    <w:tbl>
                        <w:tblPr><w:tblStyle w:val="FxTable"/><w:tblLook w:val="0020" w:firstRow="1"/></w:tblPr>
                        <w:tr><w:trPr><w:cnfStyle w:firstRow="1"/></w:trPr><w:tc><w:p>
                            <w:r><w:t>HeaderFx</w:t></w:r>
                        </w:p></w:tc></w:tr>
                    </w:tbl>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let styles_a = format!(
        r#"<w:styles xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}">
                <w:docDefaults><w:rPrDefault><w:rPr>
                    <w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/>
                    <w:shadow/>
                </w:rPr></w:rPrDefault></w:docDefaults>
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"/>
                <w:style w:type="paragraph" w:styleId="FancyPara">
                    <w:basedOn w:val="Normal"/>
                    <w:rPr>
                        <w:outline/>
                        <w14:textFill><w14:solidFill><w14:srgbClr w14:val="0055FF"/></w14:solidFill></w14:textFill>
                        <w14:shadow w14:dist="25400" w14:dir="2700000"><w14:srgbClr w14:val="000000"/></w14:shadow>
                    </w:rPr>
                </w:style>
                <w:style w:type="character" w:styleId="GlowChar">
                    <w:rPr>
                        <w:outline/>
                        <w:emboss/>
                        <w14:glow w14:rad="63500"><w14:srgbClr w14:val="FFCC00"/></w14:glow>
                    </w:rPr>
                </w:style>
                <w:style w:type="table" w:styleId="FxTable">
                    <w:tblStylePr w:type="firstRow">
                        <w:rPr>
                            <w:imprint/>
                            <w14:reflection w14:stA="50000" w14:endA="0"/>
                        </w:rPr>
                    </w:tblStylePr>
                </w:style>
            </w:styles>"#
    );
    let styles_b = styles_a.replace("w14:rad=\"63500\"", "w14:rad=\"127000\"");
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);

    let pkg_a = crate::tests::build_test_pkg(&doc_xml, &styles_a, &settings, None, None);
    let pkg_b = crate::tests::build_test_pkg(&doc_xml, &styles_b, &settings, None, None);
    let tok_a = StyleCascade::from_package(
        &pkg_a,
        &ThemeCatalog::default(),
        &CompatibilityProfile::from_package(&pkg_a),
    )
    .cache_token();
    let tok_b = StyleCascade::from_package(
        &pkg_b,
        &ThemeCatalog::default(),
        &CompatibilityProfile::from_package(&pkg_b),
    )
    .cache_token();
    assert_ne!(
        tok_a, tok_b,
        "w14 effect change must invalidate StyleCascade cache_token"
    );

    let measurer = crate::tests::bundled_measurer();
    let layout_a =
        layout_document_full(&pkg_a, &measurer, None, &LayoutOptions::default()).expect("layout a");
    let layout_b =
        layout_document_full(&pkg_b, &measurer, None, &LayoutOptions::default()).expect("layout b");
    assert_ne!(
        layout_a.pages[0].content_hash(),
        layout_b.pages[0].content_hash(),
        "w14 effect change must update PageLayout content_hash"
    );

    let paras = crate::tests::collect_paragraphs(&layout_a, 0);
    let p0_runs: Vec<_> = paras[0].lines.iter().flat_map(|l| l.runs.iter()).collect();
    assert_eq!(p0_runs.len(), 3, "expected 3 distinct effect runs");
    assert_cascaded_para_runs(&p0_runs);

    let tbl_run = first_table_run(&layout_a.pages[0]).expect("table HeaderFx run");
    assert_eq!(tbl_run.utf16_len, "HeaderFx".encode_utf16().count() as u32);
    assert!(tbl_run.legacy_effects.is_imprint());
    assert!(
        tbl_run
            .text_effects()
            .is_some_and(|f| f.reflection.is_some())
    );
}

fn assert_cascaded_para_runs(p0_runs: &[&crate::PositionedRun]) {
    let r0 = p0_runs[0];
    assert_eq!(r0.utf16_len, "Inherited".encode_utf16().count() as u32);
    assert!(
        r0.legacy_effects.is_shadow(),
        "inherited docDefaults shadow"
    );
    assert!(
        r0.legacy_effects.is_outline(),
        "inherited FancyPara outline"
    );
    assert!(
        r0.text_effects()
            .is_some_and(|f| f.shadow.is_some() && f.text_fill.is_some())
    );

    let r1 = p0_runs[1];
    assert_eq!(r1.utf16_len, "DirectOff".encode_utf16().count() as u32);
    assert!(
        !r1.legacy_effects.is_outline(),
        "direct w:outline w:val=0 clears inherited outline"
    );
    assert!(r1.legacy_effects.is_shadow());

    let r2 = p0_runs[2];
    assert_eq!(
        r2.utf16_len,
        "CharColorClearsFill".encode_utf16().count() as u32
    );
    assert!(
        !r2.legacy_effects.is_outline(),
        "rStyle w:outline XOR-toggles FancyPara outline OFF"
    );
    assert!(r2.legacy_effects.is_emboss());
    let fx2 = r2.text_effects().expect("fx2");
    assert!(fx2.glow.is_some(), "char style glow retained");
    assert!(fx2.shadow.is_some(), "para shadow retained across slots");
    assert!(
        fx2.text_fill.is_none(),
        "direct w:color clears inherited w14:textFill"
    );
}

fn first_table_run(page: &crate::PageLayout) -> Option<&crate::PositionedRun> {
    page.columns
        .iter()
        .flat_map(|col| col.blocks.iter())
        .filter_map(|blk| match blk {
            BlockBox::Table(tbl) => Some(tbl),
            _ => None,
        })
        .flat_map(|tbl| tbl.rows.iter())
        .flat_map(|row| row.cells.iter())
        .flat_map(|cell| cell.blocks.iter())
        .filter_map(|b| match b {
            BlockBox::Paragraph(p) => Some(p),
            _ => None,
        })
        .flat_map(|p| p.lines.iter())
        .flat_map(|l| l.runs.iter())
        .next()
}

#[test]
fn wordart_prst_tx_warp_flows_to_drawing_box_and_content_hash() {
    let make_doc = |prst: &str| {
        format!(
            r#"<w:document xmlns:w="{WML_NS}"
                    xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"
                    xmlns:a="{DRAWINGML_NS}"
                    xmlns:wps="{WPS_NS}">
                    <w:body>
                        <w:p><w:r><w:drawing><wp:inline>
                            <wp:extent cx="2743200" cy="914400"/>
                            <a:graphic><a:graphicData uri="{WPS_NS}">
                                <wps:wsp>
                                    <wps:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr>
                                    <wps:txbx><w:txbxContent><w:p><w:r><w:t>WordArt</w:t></w:r></w:p></w:txbxContent></wps:txbx>
                                    <wps:bodyPr>
                                        <a:prstTxWarp prst="{prst}"><a:avLst><a:gd name="adj1" fmla="val 18000"/></a:avLst></a:prstTxWarp>
                                    </wps:bodyPr>
                                </wps:wsp>
                            </a:graphicData></a:graphic>
                        </wp:inline></w:drawing></w:r></w:p>
                        <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                    </w:body>
                </w:document>"#
        )
    };
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"/></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg1 =
        crate::tests::build_test_pkg(&make_doc("textArchUp"), &styles, &settings, None, None);
    let pkg2 = crate::tests::build_test_pkg(&make_doc("textWave1"), &styles, &settings, None, None);
    let measurer = crate::tests::bundled_measurer();
    let l1 = layout_document_full(&pkg1, &measurer, None, &LayoutOptions::default()).expect("l1");
    let l2 = layout_document_full(&pkg2, &measurer, None, &LayoutOptions::default()).expect("l2");
    assert_ne!(l1.pages[0].content_hash(), l2.pages[0].content_hash());
    let paras1 = crate::tests::collect_paragraphs(&l1, 0);
    let db1 = paras1[0]
        .lines
        .iter()
        .flat_map(|l| l.spacers.iter())
        .find_map(|sp| match &sp.kind {
            InlineSpacerKind::InlineDrawing(Some(d)) => Some(d),
            _ => None,
        })
        .expect("inline wordart drawing");
    let warp = db1.text_warp.as_ref().expect("text_warp attached");
    assert_eq!(warp.preset, TextWarpPreset::ArchUp);
    assert_eq!(warp.adj1, Some(18_000.0));
}

#[test]
fn dml_txbody_forwards_italic_latin_typeface_and_ln_dash_cap() {
    let wp_ns = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{wp_ns}" xmlns:a="{DRAWINGML_NS}" xmlns:wps="{WPS_NS}">
                <w:body>
                    <w:p><w:r><w:drawing><wp:inline>
                        <wp:extent cx="2743200" cy="914400"/>
                        <a:graphic><a:graphicData uri="{DRAWINGML_NS}">
                            <a:sp>
                                <a:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></a:spPr>
                                <a:txBody>
                                    <a:bodyPr><a:prstTxWarp prst="textCurveUp"><a:avLst/></a:prstTxWarp></a:bodyPr>
                                    <a:p>
                                        <a:r>
                                            <a:rPr sz="2400"><a:latin typeface="Calibri"/></a:rPr>
                                            <a:t>Plain </a:t>
                                        </a:r>
                                        <a:r>
                                            <a:rPr sz="2400" b="1" i="1">
                                                <a:latin typeface="Liberation Serif"/>
                                                <a:solidFill><a:srgbClr val="1155AA"/></a:solidFill>
                                                <a:ln w="19050" cap="rnd">
                                                    <a:solidFill><a:srgbClr val="FF0000"/></a:solidFill>
                                                    <a:prstDash val="dash"/>
                                                </a:ln>
                                            </a:rPr>
                                            <a:t>DmlStyled</a:t>
                                        </a:r>
                                    </a:p>
                                </a:txBody>
                            </a:sp>
                        </a:graphicData></a:graphic>
                    </wp:inline></w:drawing></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"/></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = crate::tests::build_test_pkg(&doc_xml, &styles, &settings, None, None);
    let measurer = crate::tests::bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let paras = crate::tests::collect_paragraphs(&layout, 0);
    let db = paras[0]
        .lines
        .iter()
        .flat_map(|l| l.spacers.iter())
        .find_map(|sp| match &sp.kind {
            InlineSpacerKind::InlineDrawing(Some(d)) => Some(d),
            _ => None,
        })
        .expect("dml drawing");
    assert_eq!(
        db.text_warp.as_ref().map(|w| w.preset),
        Some(TextWarpPreset::CurveUp)
    );
    let BlockBox::Paragraph(p) = &db.textbox_blocks[0] else {
        panic!("expected textbox paragraph");
    };
    let plain_run = &p.lines[0].runs[0];
    let styled_run = &p.lines[0].runs[1];
    assert!(
        styled_run.font_key != plain_run.font_key
            || (styled_run.synthesis.faux_italic && styled_run.synthesis.faux_bold),
        "expected a:latin typeface / bold / italic to change shaped font_key or synthesis"
    );
    let outline = styled_run
        .text_effects()
        .and_then(|fx| fx.text_outline.as_ref())
        .expect("a:ln text_outline");
    assert_eq!(outline.cap, TextOutlineCap::Round);
    assert_eq!(outline.dash, TextOutlineDash::Dash);
    assert!((outline.width_pt - 1.5).abs() < 1e-3);
}
