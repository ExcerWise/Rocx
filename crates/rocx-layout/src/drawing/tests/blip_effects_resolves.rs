use super::*;

#[test]
fn parse_blip_effects_resolves_drawingml_and_a14_artistic_filters() {
    use rocx_contracts::ArtisticImageEffect;
    use rocx_store::{A14_NS, MC_NS};

    let theme = sample_theme();

    let a14_ns = XmlNamespace::from_uri(A14_NS);
    let blip = el_n(
        XmlNamespace::DrawingMl,
        PrefixTag::A,
        "blip",
        Vec::new(),
        vec![
            el_n(
                XmlNamespace::DrawingMl,
                PrefixTag::A,
                "duotone",
                Vec::new(),
                vec![
                    el_n(
                        XmlNamespace::DrawingMl,
                        PrefixTag::A,
                        "srgbClr",
                        vec![attr(XmlNamespace::None, "val", "000000")],
                        Vec::new(),
                    ),
                    el_n(
                        XmlNamespace::DrawingMl,
                        PrefixTag::A,
                        "schemeClr",
                        vec![attr(XmlNamespace::None, "val", "accent1")],
                        Vec::new(),
                    ),
                ],
            ),
            el_n(
                XmlNamespace::DrawingMl,
                PrefixTag::A,
                "clrChange",
                Vec::new(),
                vec![
                    el_n(
                        XmlNamespace::DrawingMl,
                        PrefixTag::A,
                        "clrFrom",
                        Vec::new(),
                        vec![el_n(
                            XmlNamespace::DrawingMl,
                            PrefixTag::A,
                            "srgbClr",
                            vec![attr(XmlNamespace::None, "val", "FFFFFF")],
                            Vec::new(),
                        )],
                    ),
                    el_n(
                        XmlNamespace::DrawingMl,
                        PrefixTag::A,
                        "clrTo",
                        Vec::new(),
                        vec![el_n(
                            XmlNamespace::DrawingMl,
                            PrefixTag::A,
                            "srgbClr",
                            vec![attr(XmlNamespace::None, "val", "000000")],
                            vec![el_n(
                                XmlNamespace::DrawingMl,
                                PrefixTag::A,
                                "alpha",
                                vec![attr(XmlNamespace::None, "val", "0")],
                                Vec::new(),
                            )],
                        )],
                    ),
                ],
            ),
            el_n(
                XmlNamespace::DrawingMl,
                PrefixTag::A,
                "hsl",
                vec![
                    attr(XmlNamespace::None, "hue", "5400000"),
                    attr(XmlNamespace::None, "sat", "50000"),
                    attr(XmlNamespace::None, "lum", "-20000"),
                ],
                Vec::new(),
            ),
            el_n(
                XmlNamespace::DrawingMl,
                PrefixTag::A,
                "tint",
                vec![
                    attr(XmlNamespace::None, "hue", "10800000"),
                    attr(XmlNamespace::None, "amt", "40000"),
                ],
                Vec::new(),
            ),
            el_n(
                XmlNamespace::DrawingMl,
                PrefixTag::A,
                "blur",
                vec![attr(XmlNamespace::None, "rad", "38100")],
                Vec::new(),
            ),
            el_n(
                XmlNamespace::DrawingMl,
                PrefixTag::A,
                "extLst",
                Vec::new(),
                vec![el_n(
                    XmlNamespace::DrawingMl,
                    PrefixTag::A,
                    "ext",
                    vec![attr(
                        XmlNamespace::None,
                        "uri",
                        "{BEBA8EAE-BF5A-486C-A8C5-ECC9F3942E4B}",
                    )],
                    vec![el_n(
                        XmlNamespace::from_uri(MC_NS),
                        PrefixTag::Custom,
                        "AlternateContent",
                        Vec::new(),
                        vec![
                            el_n(
                                XmlNamespace::from_uri(MC_NS),
                                PrefixTag::Custom,
                                "Choice",
                                vec![attr(XmlNamespace::None, "Requires", "a14")],
                                vec![el_n(
                                    a14_ns.clone(),
                                    PrefixTag::Custom,
                                    "imgProps",
                                    Vec::new(),
                                    vec![el_n(
                                        a14_ns.clone(),
                                        PrefixTag::Custom,
                                        "imgLayer",
                                        Vec::new(),
                                        vec![el_n(
                                            a14_ns.clone(),
                                            PrefixTag::Custom,
                                            "imgEffect",
                                            Vec::new(),
                                            vec![el_n(
                                                a14_ns.clone(),
                                                PrefixTag::Custom,
                                                "artisticPencilSketch",
                                                vec![attr(XmlNamespace::None, "pressure", "65")],
                                                Vec::new(),
                                            )],
                                        )],
                                    )],
                                )],
                            ),
                            el_n(
                                XmlNamespace::from_uri(MC_NS),
                                PrefixTag::Custom,
                                "Fallback",
                                Vec::new(),
                                vec![el_n(
                                    a14_ns.clone(),
                                    PrefixTag::Custom,
                                    "imgEffect",
                                    Vec::new(),
                                    vec![el_n(
                                        a14_ns,
                                        PrefixTag::Custom,
                                        "artisticInvert",
                                        Vec::new(),
                                        Vec::new(),
                                    )],
                                )],
                            ),
                        ],
                    )],
                )],
            ),
        ],
    );

    let blip_el = blip.as_element().unwrap();
    let fx = super::super::parse_blip_effects(blip_el, &theme);
    assert_eq!(fx.duotone, Some([[0, 0, 0, 255], [0x44, 0x72, 0xC4, 255]]));
    assert_eq!(fx.color_change_from, Some([255, 255, 255, 255]));
    assert_eq!(fx.color_change_to, Some([0, 0, 0, 0]));
    assert_eq!(fx.hue_shift_deg, 90);
    assert_eq!(fx.saturation, 50);
    assert_eq!(fx.lum_shift, -20);
    assert_eq!(fx.tint_hue_deg, 180);
    assert_eq!(fx.tint_amount, 40);
    assert!((fx.blur_radius_px - 4.0).abs() < 0.01);
    assert_eq!(fx.artistic_effect, ArtisticImageEffect::PencilSketch);
    assert_eq!(fx.artistic_param, 65);
    assert!(fx.validate().is_ok());
}

#[test]
fn inkml_content_part_and_inline_ink_resolve_strokes_and_caps() {
    use rocx_store::W14_NS;

    use crate::limits::{MAX_INK_POINTS, MAX_INK_STROKES};

    let mut pkg = OoxmlPackage::new_blank();
    let main_part = pkg.main_part_id().clone();
    let ink_part = PartId::new("word/ink/ink1.xml").expect("ink part");
    let ink_xml = br##"<?xml version="1.0" encoding="UTF-8"?>
            <inkml:ink xmlns:inkml="http://www.w3.org/2003/InkML">
                <inkml:definitions>
                    <inkml:context xml:id="ctx1">
                        <inkml:inkSource xml:id="src1">
                            <inkml:traceFormat>
                                <inkml:channel name="X" type="integer" units="himetric"/>
                                <inkml:channel name="Y" type="integer" units="himetric"/>
                            </inkml:traceFormat>
                        </inkml:inkSource>
                    </inkml:context>
                    <inkml:brush xml:id="br1">
                        <inkml:brushProperty name="color" value="#CC2244"/>
                        <inkml:brushProperty name="width" value="254" units="himetric"/>
                        <inkml:brushProperty name="transparency" value="0.25"/>
                    </inkml:brush>
                </inkml:definitions>
                <inkml:trace contextRef="#ctx1" brushRef="#br1">0 0, '1270 '635, '1270 '635</inkml:trace>
            </inkml:ink>"##;
    let raw_ink = rocx_store::read_xml_bounded(ink_xml, &rocx_contracts::ResourceLimits::DEFAULT)
        .expect("parse ink xml");
    let mut ink_warnings = rocx_store::WarningCollector::new(16);
    let modeled_ink = rocx_store::build_ooxml_part(
        ink_part,
        "application/inkml+xml",
        &raw_ink,
        &mut ink_warnings,
    )
    .expect("build ink part");
    rocx_store::ensure_part(&mut pkg, modeled_ink).expect("ensure ink part");
    let rel_id = add_relationship(
        &mut pkg,
        Some(&main_part),
        "http://schemas.microsoft.com/office/2007/relationships/customXml",
        "ink/ink1.xml",
        TargetMode::Internal,
    )
    .expect("ink rel");

    let w14_ns = XmlNamespace::from_uri(W14_NS);
    let cp_node = el_n(
        w14_ns,
        PrefixTag::W14,
        "contentPart",
        vec![attr(XmlNamespace::Rels, "id", &rel_id)],
        vec![el_n(
            XmlNamespace::from_uri(W14_NS),
            PrefixTag::W14,
            "xfrm",
            Vec::new(),
            vec![el_n(
                XmlNamespace::DrawingMl,
                PrefixTag::A,
                "ext",
                vec![
                    attr(XmlNamespace::None, "cx", "1270000"),
                    attr(XmlNamespace::None, "cy", "635000"),
                ],
                Vec::new(),
            )],
        )],
    );
    let mut resolved = resolve_inline_drawing(
        cp_node.as_element().unwrap(),
        &main_part,
        Some(&pkg),
        &ThemeCatalog::default(),
        super::super::DrawingResolveOptions::default(),
    )
    .expect("w14:contentPart resolves InkML");
    assert!((resolved.drawing.rect.width() - 100.0).abs() < 1e-6);
    assert!((resolved.drawing.rect.height() - 50.0).abs() < 1e-6);
    let ink = &resolved
        .drawing
        .style_extras
        .as_ref()
        .expect("style_extras")
        .ink_strokes;
    assert_eq!(ink.len(), 1);
    let stroke = &ink[0];
    assert_eq!(stroke.color, RgbColor::new(0xCC, 0x22, 0x44));
    assert!((stroke.alpha - 0.75).abs() < 1e-4);
    assert!((stroke.width_pt - 7.2).abs() < 0.05);
    assert_eq!(stroke.points_pt.len(), 3);
    assert!((stroke.points_pt[2].0 - 72.0).abs() < 0.1);
    assert!((stroke.points_pt[2].1 - 36.0).abs() < 0.1);

    super::super::scale_drawing_geometry_for_resize(&mut resolved.drawing, 2.0, 2.0);
    let scaled_ink = &resolved
        .drawing
        .style_extras
        .as_ref()
        .expect("style_extras")
        .ink_strokes;
    assert!((scaled_ink[0].points_pt[2].0 - 144.0).abs() < 0.2);

    // Inline <inkml:ink> inside <w:drawing> resolves without external part.
    let ink_ns = XmlNamespace::from_uri("http://www.w3.org/2003/InkML");
    let inline_ink_drawing = el_n(
        XmlNamespace::Wml,
        PrefixTag::W,
        "drawing",
        Vec::new(),
        vec![el_n(
            XmlNamespace::Wp,
            PrefixTag::Wp,
            "inline",
            Vec::new(),
            vec![
                el_n(
                    XmlNamespace::Wp,
                    PrefixTag::Wp,
                    "extent",
                    vec![
                        attr(XmlNamespace::None, "cx", "914400"),
                        attr(XmlNamespace::None, "cy", "457200"),
                    ],
                    Vec::new(),
                ),
                el_n(
                    XmlNamespace::DrawingMl,
                    PrefixTag::A,
                    "graphic",
                    Vec::new(),
                    vec![el_n(
                        XmlNamespace::DrawingMl,
                        PrefixTag::A,
                        "graphicData",
                        Vec::new(),
                        vec![el_n(
                            ink_ns.clone(),
                            PrefixTag::Custom,
                            "ink",
                            Vec::new(),
                            vec![el_n(
                                ink_ns,
                                PrefixTag::Custom,
                                "trace",
                                Vec::new(),
                                vec![txt_n(999_001, "0 0, 72 36")],
                            )],
                        )],
                    )],
                ),
            ],
        )],
    );
    let inline_ink = resolve_inline_drawing(
        inline_ink_drawing.as_element().unwrap(),
        &main_part,
        Some(&pkg),
        &ThemeCatalog::default(),
        super::super::DrawingResolveOptions::default(),
    )
    .expect("inline inkml inside w:drawing resolves");
    assert_eq!(
        inline_ink
            .drawing
            .style_extras
            .as_ref()
            .expect("inline ink style_extras")
            .ink_strokes
            .len(),
        1
    );

    // Verify MAX_INK_STROKES & MAX_INK_POINTS cap enforcement on oversized InkML.
    let mut huge_xml = String::from(r#"<inkml:ink xmlns:inkml="http://www.w3.org/2003/InkML">"#);
    for i in 0..(MAX_INK_STROKES + 10) {
        huge_xml.push_str(&format!(
            "<inkml:trace>0 0, 10 10, 20 {}</inkml:trace>",
            i % 50
        ));
    }
    huge_xml.push_str("</inkml:ink>");
    let parsed =
        crate::inkml::parse_inkml_from_xml_bytes(huge_xml.as_bytes(), Some((100.0, 100.0)))
            .expect("capped inkml");
    assert!(parsed.strokes.len() <= MAX_INK_STROKES);
    let total_pts: usize = parsed.strokes.iter().map(|s| s.points_pt.len()).sum();
    assert!(total_pts <= MAX_INK_POINTS);
}
