use std::collections::BTreeSet;

use kurbo::Rect;
use rocx_contracts::ShapePresetKind;
use rocx_store::{DRAWINGML_NS, OoxmlPackage};

use super::{
    GuideEnv, LineEndArrowSpec, ShapePathFillMode, apply_open_path_arrowheads,
    build_custom_geometry, build_preset_bez_path_with_guides,
};
use crate::theme::RgbColor;

fn parse_first_cust_geom(inner_xml: &str) -> rocx_store::OoxmlElement {
    use rocx_contracts::ResourceLimits;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
        REL_TYPE_OFFICE_DOCUMENT, WML_NS, write_zip_deterministic,
    };
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:a="{DRAWINGML_NS}"><w:body>{inner_xml}</w:body></w:document>"#
    );
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), rels.as_bytes()),
        ("word/document.xml".to_owned(), doc.as_bytes()),
    ])
    .expect("zip");
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("pkg")
        .0;
    let main = pkg.part(pkg.main_part_id()).expect("main");
    fn find(el: &rocx_store::OoxmlElement) -> Option<rocx_store::OoxmlElement> {
        if el.local_name.as_ref() == "custGeom" {
            return Some(el.clone());
        }
        for ch in &el.children {
            if let rocx_store::OoxmlNode::Element(ce) = ch
                && let Some(hit) = find(ce)
            {
                return Some(hit);
            }
        }
        None
    }
    find(&main.root).expect("custGeom")
}

#[test]
fn guide_env_evaluates_all_17_operators_and_guards_extremes() {
    let env = GuideEnv::new(200.0, 100.0);
    assert!((env.eval_fmla("val 42") - 42.0).abs() < 1e-6);
    assert!((env.eval_fmla("*/ w 3 4") - 150.0).abs() < 1e-6);
    assert!((env.eval_fmla("+- w h 50") - 250.0).abs() < 1e-6);
    assert!((env.eval_fmla("+/ w h 3") - 100.0).abs() < 1e-6);
    assert!((env.eval_fmla("?: 1 w h") - 200.0).abs() < 1e-6);
    assert!((env.eval_fmla("?: 0 w h") - 100.0).abs() < 1e-6);
    assert!((env.eval_fmla("abs -75") - 75.0).abs() < 1e-6);
    assert!((env.eval_fmla("at2 1 1") - 45.0 * 60_000.0).abs() < 1e-3);
    assert!((env.eval_fmla("cat2 10 3 4") - 6.0).abs() < 1e-6);
    assert!((env.eval_fmla("sat2 10 3 4") - 8.0).abs() < 1e-6);
    assert!((env.eval_fmla("cos 100 cd4")).abs() < 1e-6);
    assert!((env.eval_fmla("sin 100 cd4") - 100.0).abs() < 1e-6);
    assert!((env.eval_fmla("tan 100 2700000") - 100.0).abs() < 1e-6);
    assert!((env.eval_fmla("max wd2 hd2") - 100.0).abs() < 1e-6);
    assert!((env.eval_fmla("min wd4 hd4") - 25.0).abs() < 1e-6);
    assert!((env.eval_fmla("mod 3 4 12") - 13.0).abs() < 1e-6);
    assert!((env.eval_fmla("pin 10 500 80") - 80.0).abs() < 1e-6);
    assert!((env.eval_fmla("sqrt 144") - 12.0).abs() < 1e-6);
    assert!((env.resolve("ssd4") - 25.0).abs() < 1e-6);
    assert!((env.resolve("5cd8") - 13_500_000.0).abs() < 1e-6);
    assert_eq!(env.eval_fmla("*/ w 1 0"), 0.0);
    assert_eq!(env.eval_fmla("sqrt -9"), 0.0);
}

#[test]
fn cust_geom_evaluates_gd_lst_arc_to_and_per_subpath_fill_stroke() {
    let cust = parse_first_cust_geom(
        r#"<a:custGeom>
                <a:avLst><a:gd name="adj1" fmla="val 20"/></a:avLst>
                <a:gdLst>
                    <a:gd name="rx" fmla="+- wd2 adj1 0"/>
                    <a:gd name="halfW" fmla="val wd2"/>
                </a:gdLst>
                <a:pathLst>
                    <a:path w="200" h="100" fill="lighten" stroke="0">
                        <a:moveTo><a:pt x="halfW" y="0"/></a:moveTo>
                        <a:arcTo wR="50" hR="50" stAng="16200000" swAng="5400000"/>
                        <a:lnTo><a:pt x="rx" y="h"/></a:lnTo>
                        <a:close/>
                    </a:path>
                    <a:path w="200" h="100" fill="none" stroke="1">
                        <a:moveTo><a:pt x="0" y="0"/></a:moveTo>
                        <a:lnTo><a:pt x="w" y="h"/></a:lnTo>
                    </a:path>
                </a:pathLst>
            </a:custGeom>"#,
    );
    let subpaths =
        build_custom_geometry(&cust, Rect::new(10.0, 20.0, 210.0, 120.0)).expect("subpaths");
    assert_eq!(subpaths.len(), 2);
    assert_eq!(subpaths[0].fill_mode, ShapePathFillMode::Lighten);
    assert!(!subpaths[0].stroke);
    assert!(subpaths[0].path.elements().len() >= 4);
    assert_eq!(subpaths[1].fill_mode, ShapePathFillMode::None);
    assert!(subpaths[1].stroke);
    let (_trimmed, arrows) = apply_open_path_arrowheads(
        subpaths[1].path.clone(),
        Some(LineEndArrowSpec {
            kind: "oval",
            width_mult: 3.5,
            len_mult: 3.5,
        }),
        Some(LineEndArrowSpec {
            kind: "triangle",
            width_mult: 3.5,
            len_mult: 5.0,
        }),
        RgbColor::new(0x11, 0x22, 0x33),
        2.0,
    );
    assert_eq!(arrows.len(), 2);
}

#[test]
fn all_187_presets_non_empty_and_unique_except_straight_connector() {
    let rect = Rect::new(0.0, 0.0, 120.0, 80.0);
    let mut seen = BTreeSet::new();
    for kind in ShapePresetKind::ALL {
        let p =
            build_preset_bez_path_with_guides(kind.as_prst_str(), rect, &[]).expect("preset path");
        assert!(!p.elements().is_empty(), "empty {:?}", kind);
        let svg = p.to_svg();
        if kind != ShapePresetKind::StraightConnector1 {
            assert!(seen.insert(svg), "duplicate svg for {:?}", kind);
        }
    }
    assert_eq!(seen.len(), ShapePresetKind::ALL.len() - 1);
    let s8_a = build_preset_bez_path_with_guides("star8", rect, &[("adj".into(), 0.2)])
        .unwrap()
        .to_svg();
    let s8_b = build_preset_bez_path_with_guides("star8", rect, &[("adj".into(), 0.7)])
        .unwrap()
        .to_svg();
    assert_ne!(s8_a, s8_b);
}

#[test]
fn guide_op_pin_handles_non_finite_operands_without_panicking() {
    assert_eq!(super::eval_guide_op("pin", f64::NAN, 5.0, f64::NAN), 0.0);
    assert_eq!(
        super::eval_guide_op("pin", f64::INFINITY, 5.0, f64::NEG_INFINITY),
        0.0
    );
    assert_eq!(super::eval_guide_op("pin", 10.0, 25.0, 20.0), 20.0);
    assert_eq!(super::eval_guide_op("pin", 20.0, 5.0, 10.0), 10.0);
}
