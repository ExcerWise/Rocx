use std::sync::Arc;

use kurbo::{PathEl, Point, Rect};
use rocx_contracts::{PartId, ShapeStrokeDash};
use rocx_store::{
    OoxmlPackage, REL_TYPE_IMAGE, TargetMode, VML_NS, WML_NS, add_relationship, ensure_raw_part,
};

use super::{
    MAX_VML_GROUP_DEPTH, MAX_VML_PATH_COMMANDS, VmlFormulaEnv, parse_vml_path,
    resolve_vml_pict_shape,
};
use crate::drawing::DrawingResolveOptions;
use crate::line_break::{LayoutOptions, layout_document_full};
use crate::model::{BlockBox, DrawingBox, ShapeFill};
use crate::shape_geom::ShapePathFillMode;
use crate::tests::{build_test_pkg, bundled_measurer};
use crate::text_effects::{
    TextOutlineCap, TextOutlineCompound, TextOutlineDash, TextOutlineJoin, TextWarpPreset,
};
use crate::theme::RgbColor;

const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const O_NS: &str = "urn:schemas-microsoft-com:office:office";
const W10_NS: &str = "urn:schemas-microsoft-com:office:word";

fn wrap_doc(body: &str) -> String {
    format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:v="{VML_NS}" xmlns:o="{O_NS}" xmlns:w10="{W10_NS}" xmlns:r="{R_NS}">
                <w:body>
                    {body}
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
    )
}

fn layout_vml_doc(body: &str) -> crate::DocumentLayout {
    let pkg = build_test_pkg(
        &wrap_doc(body),
        &format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#),
        &format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#),
        None,
        None,
    );
    layout_document_full(&pkg, &bundled_measurer(), None, &LayoutOptions::default())
        .expect("layout vml doc")
}

fn collect_page_drawings(layout: &crate::DocumentLayout) -> Vec<Arc<DrawingBox>> {
    let mut out = Vec::new();
    for p in layout.pages.iter() {
        for a in p.floating_anchors.iter() {
            if let Some(d) = &a.drawing {
                out.push(Arc::clone(d));
            }
        }
        for col in p.columns.iter() {
            for blk in col.blocks.iter() {
                if let BlockBox::Paragraph(para) = blk {
                    for line in para.lines.iter() {
                        for sp in line.spacers.iter() {
                            if let crate::InlineSpacerKind::InlineDrawing(Some(d)) = &sp.kind {
                                out.push(Arc::clone(d));
                            }
                        }
                    }
                }
            }
        }
    }
    out
}

#[test]
fn vml_formulas_cover_all_operators() {
    let env = VmlFormulaEnv {
        adj: vec![500.0, 250.0],
        vars: vec![100.0, 200.0],
        width: 1000.0,
        height: 1000.0,
        xcenter: 500.0,
        ycenter: 500.0,
        pixel_w: 100.0,
        pixel_h: 100.0,
        pixel_lw: 1.0,
        line_drawn: 1.0,
    };
    let cases = [
        ("val #0", 500.0, 1e-6),
        ("sum @0 @1 50", 250.0, 1e-6),
        ("prod 10 20 4", 50.0, 1e-6),
        ("prod 10 20 0", 0.0, 1e-6),
        ("mid 100 300", 200.0, 1e-6),
        ("abs -42", 42.0, 1e-6),
        ("min 10 20", 10.0, 1e-6),
        ("max 10 20", 20.0, 1e-6),
        ("if 1 11 22", 11.0, 1e-6),
        ("if -1 11 22", 22.0, 1e-6),
        ("mod 3 4 12", 13.0, 1e-6),
        ("sqrt 81", 9.0, 1e-6),
        ("sqrt -9", 0.0, 1e-6),
        ("atan2 0 100", 90.0 * 65_536.0, 1e-3),
        ("sin 100 5898240", 100.0, 1e-3),
        ("cos 100 0", 100.0, 1e-3),
        ("tan 100 2949120", 100.0, 1e-3),
        ("tan 1e308 5242880", 0.0, 1e-3),
        ("sinatan2 100 0 10", 100.0, 1e-3),
        ("cosatan2 100 10 0", 100.0, 1e-3),
        ("sumangle 5898240 45 15", 120.0 * 65_536.0, 1e-3),
        ("ellipse 0 100 50", 50.0, 1e-3),
        ("ellipse 100 0 50", 0.0, 1e-3),
    ];
    for (eqn, exp, tol) in cases {
        assert!((env.eval_eqn(eqn) - exp).abs() < tol, "eqn {eqn}");
    }
}

#[test]
fn vml_path_commands_cover_all_verbs_and_subpath_flags() {
    let env = VmlFormulaEnv {
        adj: vec![500.0, 250.0],
        vars: vec![100.0, 200.0],
        width: 1000.0,
        height: 1000.0,
        xcenter: 500.0,
        ycenter: 500.0,
        pixel_w: 100.0,
        pixel_h: 100.0,
        pixel_lw: 1.0,
        line_drawn: 1.0,
    };
    let path_str = "m,l0@0,200,200r100,0t50,50c100,100,200,100,300,200v10,10,20,20,30,0qb400,50,500,200x nf e \
            m100,100at0,0,1000,1000,500,0,1000,500wa0,0,1000,1000,1000,500,500,1000 ns e \
            ar0,0,1000,1000,500,0,0,500wr0,0,1000,1000,0,500,500,0ae500,500,200,200,0,5898240al500,500,200,200,0,-5898240e";
    let subs = parse_vml_path(
        path_str,
        &env,
        (0.0, 0.0),
        (1000.0, 1000.0),
        Rect::new(0.0, 0.0, 100.0, 100.0),
    );
    assert!(
        subs.iter()
            .any(|s| s.fill_mode == ShapePathFillMode::None && s.stroke)
    );
    assert!(
        subs.iter()
            .any(|s| s.fill_mode == ShapePathFillMode::Norm && !s.stroke)
    );
    assert!(subs.iter().any(|s| {
        s.path
            .elements()
            .iter()
            .any(|e| matches!(e, PathEl::CurveTo(..)))
    }));
    assert!(subs.iter().any(|s| {
        s.path
            .elements()
            .iter()
            .any(|e| matches!(e, PathEl::QuadTo(..)))
    }));
    assert!(subs.iter().any(|s| {
        s.path
            .elements()
            .iter()
            .any(|e| matches!(e, PathEl::ClosePath))
    }));
}

#[test]
fn vml_coordorigin_negative_and_hostile_zero_coordsize_and_overflow_bounds() {
    let env = VmlFormulaEnv::build(
        vec![0.0; 10],
        None,
        (100.0, 100.0),
        (-50.0, -50.0),
        100.0,
        100.0,
        1.0,
    );
    let subs = parse_vml_path(
        "m-50,-50 l50,50 e",
        &env,
        (-50.0, -50.0),
        (100.0, 100.0),
        Rect::new(0.0, 0.0, 200.0, 100.0),
    );
    assert_eq!(subs.len(), 1);
    let els = subs[0].path.elements();
    assert_eq!(els[0], PathEl::MoveTo(Point::new(0.0, 0.0)));
    assert_eq!(els[1], PathEl::LineTo(Point::new(200.0, 100.0)));

    // Hostile coordsize="0,0" must return empty safely without NaN/Inf.
    assert!(
        parse_vml_path(
            "m0,0l100,100e",
            &env,
            (0.0, 0.0),
            (0.0, 0.0),
            Rect::new(0.0, 0.0, 100.0, 100.0),
        )
        .is_empty()
    );

    // Hostile huge path command count is bounded by MAX_VML_PATH_COMMANDS.
    let mut huge = String::from("m0,0");
    for i in 0..(MAX_VML_PATH_COMMANDS + 500) {
        huge.push_str(&format!("l{},10", i % 100));
    }
    huge.push('e');
    let bounded = parse_vml_path(
        &huge,
        &env,
        (0.0, 0.0),
        (100.0, 100.0),
        Rect::new(0.0, 0.0, 100.0, 100.0),
    );
    assert_eq!(bounded.len(), 1);
    assert!(bounded[0].path.elements().len() <= MAX_VML_PATH_COMMANDS + 2);
}

#[test]
fn vml_shapetype_inheritance_from_earlier_pict_and_override() {
    let body = r##"
            <w:p><w:r><w:pict>
                <v:shapetype id="_x0000_t5" coordsize="21600,21600" adj="10800" path="m@0,l,21600r21600,xe" fillcolor="#FF0000" strokecolor="#0000FF">
                    <v:formulas>
                        <v:f eqn="val #0"/>
                    </v:formulas>
                </v:shapetype>
                <v:rect style="width:10pt;height:10pt" filled="f" stroked="f"/>
            </w:pict></w:r></w:p>
            <w:p><w:r><w:pict>
                <v:shape id="Tri1" type="#_x0000_t5" adj="5400" style="width:100pt;height:80pt" fillcolor="#00FF00"/>
            </w:pict></w:r></w:p>
        "##;
    let layout = layout_vml_doc(body);
    let drawings = collect_page_drawings(&layout);
    assert_eq!(drawings.len(), 1);
    let d = &drawings[0];
    assert_eq!(d.fill_color, Some(RgbColor::new(0, 255, 0)));
    assert_eq!(d.stroke_color, Some(RgbColor::new(0, 0, 255)));
    let vp = d.vector_path.as_ref().expect("inherited path");
    // Vertex 0 is at (@0/21600)*100 = 25pt relative to d.rect origin.
    assert_eq!(
        vp.elements()[0],
        PathEl::MoveTo(Point::new(d.rect.x0 + 25.0, d.rect.y0))
    );
}

#[test]
fn vml_line_polyline_arc_curve_and_arrowheads_layout() {
    let body = r##"
            <w:p><w:r><w:pict>
                <v:line style="position:absolute;flip:y" from="10pt,20pt" to="110pt,70pt" strokecolor="#112233" strokeweight="2pt">
                    <v:stroke dashstyle="longdash" endcap="round" joinstyle="bevel" linestyle="thickThin" startarrow="oval" startarrowwidth="narrow" startarrowlength="short" endarrow="classic" endarrowwidth="wide" endarrowlength="long"/>
                </v:line>
            </w:pict></w:r></w:p>
            <w:p><w:r><w:pict>
                <v:polyline points="0,0 100,50 200,0" coordsize="200,100" style="width:120pt;height:60pt" filled="f" strokecolor="#445566"/>
            </w:pict></w:r></w:p>
            <w:p><w:r><w:pict>
                <v:arc style="width:80pt;height:80pt" startAngle="0" endAngle="90" filled="t" fillcolor="#AABBCC" strokecolor="#111111"/>
            </w:pict></w:r></w:p>
            <w:p><w:r><w:pict>
                <v:curve style="position:absolute" from="0pt,40pt" control1="20pt,0pt" control2="60pt,80pt" to="80pt,40pt" strokecolor="#990000"/>
            </w:pict></w:r></w:p>
        "##;
    let layout = layout_vml_doc(body);
    let drawings = collect_page_drawings(&layout);
    assert_eq!(drawings.len(), 4);

    // Anchors are collected before inline drawings: [line, curve, polyline, arc].
    let line = &drawings[0];
    assert!(line.flip_v);
    assert_eq!(line.stroke_dash, ShapeStrokeDash::Dash);
    let ex = line.style_extras.as_ref().expect("line extras");
    assert_eq!(ex.stroke_prst_dash, Some(TextOutlineDash::LgDash));
    assert_eq!(ex.stroke_cap, TextOutlineCap::Round);
    assert_eq!(ex.stroke_join, TextOutlineJoin::Bevel);
    assert_eq!(ex.stroke_compound, TextOutlineCompound::ThickThin);
    assert_eq!(ex.arrowheads.len(), 2);

    // 2. Curve (anchored)
    let curve = &drawings[1];
    let curve_vp = curve.vector_path.as_ref().expect("curve path");
    assert!(
        curve_vp
            .elements()
            .iter()
            .any(|e| matches!(e, PathEl::CurveTo(..)))
    );

    // 3. Polyline (inline)
    let poly = &drawings[2];
    assert!((poly.rect.width() - 120.0).abs() < 0.1);
    let poly_vp = poly.vector_path.as_ref().expect("poly path");
    assert_eq!(poly_vp.elements().len(), 3);

    // 4. Arc with pie fill + open stroke subpaths (inline)
    let arc = &drawings[3];
    assert_eq!(arc.fill_color, Some(RgbColor::new(0xAA, 0xBB, 0xCC)));
    let arc_ex = arc.style_extras.as_ref().expect("arc subpaths");
    assert_eq!(arc_ex.subpaths.len(), 2);
    assert_eq!(arc_ex.subpaths[0].fill_mode, ShapePathFillMode::Norm);
    assert!(!arc_ex.subpaths[0].stroke);
    assert_eq!(arc_ex.subpaths[1].fill_mode, ShapePathFillMode::None);
    assert!(arc_ex.subpaths[1].stroke);
}

#[test]
fn vml_nested_group_composes_transforms_and_bounds_depth() {
    let body = r##"
            <w:p><w:r><w:pict>
                <v:group style="position:absolute;margin-left:10pt;margin-top:20pt;width:200pt;height:100pt;rotation:90" coordorigin="0,0" coordsize="200,100">
                    <v:rect style="left:0;top:0;width:100;height:50" fillcolor="#FF0000"/>
                    <v:group style="left:100;top:50;width:100;height:50" coordorigin="0,0" coordsize="100,50">
                        <v:oval style="left:0;top:0;width:100;height:50" fillcolor="#00FF00"/>
                    </v:group>
                </v:group>
            </w:pict></w:r></w:p>
        "##;
    let layout = layout_vml_doc(body);
    let drawings = collect_page_drawings(&layout);
    assert_eq!(drawings.len(), 1);
    let g = &drawings[0];
    assert_eq!(g.diagram_shapes.len(), 2);
    assert_eq!(
        g.diagram_shapes[0].fill_color,
        Some(RgbColor::new(255, 0, 0))
    );
    assert_eq!(
        g.diagram_shapes[1].fill_color,
        Some(RgbColor::new(0, 255, 0))
    );

    // Hostile nesting > MAX_VML_GROUP_DEPTH terminates cleanly without overflow.
    let mut deep_xml = String::from(r#"<w:p><w:r><w:pict>"#);
    for _ in 0..(MAX_VML_GROUP_DEPTH + 5) {
        deep_xml.push_str(r#"<v:group style="width:100pt;height:100pt" coordsize="100,100">"#);
    }
    deep_xml.push_str(r#"<v:rect style="left:0;top:0;width:50;height:50" fillcolor="red"/>"#);
    for _ in 0..(MAX_VML_GROUP_DEPTH + 5) {
        deep_xml.push_str("</v:group>");
    }
    deep_xml.push_str("</w:pict></w:r></w:p>");
    let deep_layout = layout_vml_doc(&deep_xml);
    assert!(collect_page_drawings(&deep_layout).is_empty());
}

#[test]
fn vml_body_textpath_wordart_and_fill_variants_resolve() {
    let tiny_png: Vec<u8> = vec![
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
        0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8,
        0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00,
        0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    let doc_xml = wrap_doc(
        r##"
            <w:p><w:r><w:pict>
                <v:shapetype id="_x0000_t144" o:spt="144" path="al10800,10800,10800,10800,0,11796480e"/>
                <v:shape id="BodyWordArt" type="#_x0000_t144" style="width:240pt;height:90pt;rotation:15" fillcolor="#FF0000" strokecolor="#0000FF" strokeweight="1pt">
                    <v:fill type="gradient" color2="#FFFF00" angle="90" colors="0 red;32768f yellow;65536f blue"/>
                    <v:shadow on="t" color="#333333" offset="2pt,2pt"/>
                    <v:textpath style="font-family:&quot;Arial&quot;;font-size:28pt;font-weight:bold;font-style:italic" string="HELLO VML"/>
                </v:shape>
            </w:pict></w:r></w:p>
            <w:p><w:r><w:pict>
                <v:rect style="width:100pt;height:50pt" fillcolor="#112233" stroked="f">
                    <v:fill type="pattern" r:id="rId3" color2="#FFFFFF" opacity="0.8"/>
                </v:rect>
            </w:pict></w:r></w:p>
            <w:p><w:r><w:pict>
                <v:oval style="width:80pt;height:80pt" stroked="f">
                    <v:fill type="gradientRadial" color="#FF0000" color2="#0000FF" focusposition="50%,50%" opacity="0.9" o:opacity2="0.4"/>
                </v:oval>
            </w:pict></w:r></w:p>
        "##,
    );
    let mut pkg = build_test_pkg(
        &doc_xml,
        &format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#),
        &format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#),
        None,
        None,
    );
    let doc_part = PartId::new("word/document.xml").expect("doc part");
    let pat_part = PartId::new("word/media/pat.png").expect("pat part");
    let _ = ensure_raw_part(&mut pkg, pat_part, "image/png", tiny_png);
    let rid = add_relationship(
        &mut pkg,
        Some(&doc_part),
        REL_TYPE_IMAGE,
        "media/pat.png",
        TargetMode::Internal,
    )
    .expect("add pat rel");
    assert_eq!(rid, "rId3");
    let layout = layout_document_full(&pkg, &bundled_measurer(), None, &LayoutOptions::default())
        .expect("layout wordart and fills");
    let drawings = collect_page_drawings(&layout);
    assert_eq!(drawings.len(), 3);

    // 1. Body-level WordArt
    let wa = &drawings[0];
    assert!(
        wa.vector_path.is_none(),
        "WordArt guide path must not fill background"
    );
    assert!((wa.rotation_deg - 15.0).abs() < 0.1);
    assert_eq!(
        wa.text_warp.as_ref().map(|w| w.preset),
        Some(TextWarpPreset::ArchUp)
    );
    assert_eq!(wa.textbox_blocks.len(), 1);
    let BlockBox::Paragraph(p) = &wa.textbox_blocks[0] else {
        panic!("expected ParagraphBox for WordArt");
    };
    let run = &p.lines[0].runs[0];
    assert!(run.text_effects().is_some());

    // 2. Pattern fill
    let pat = &drawings[1];
    assert!(matches!(
        pat.shape_fill.as_deref(),
        Some(ShapeFill::VmlPatternImage { .. })
    ));

    // 3. Radial gradient
    let rad = &drawings[2];
    assert!(matches!(
        rad.shape_fill.as_deref(),
        Some(ShapeFill::RadialGradient { center_x, center_y, .. })
            if (*center_x - 0.5).abs() < 1e-4 && (*center_y - 0.5).abs() < 1e-4
    ));
}

#[test]
fn vml_header_textpath_still_skipped_in_shape_resolver_and_roundrect_arcsize_scales() {
    let pkg = OoxmlPackage::new_blank();
    let hdr_part = PartId::new("word/header1.xml").expect("hdr part");
    let doc_part = PartId::new("word/document.xml").expect("doc part");
    let doc_xml = wrap_doc(
        r#"<w:p><w:r><w:pict><v:shape style="width:100pt;height:40pt"><v:textpath string="WM"/></v:shape></w:pict></w:r></w:p>"#,
    );
    let body_pkg = build_test_pkg(
        &doc_xml,
        &format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#),
        &format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#),
        None,
        None,
    );
    let root = &body_pkg.part(&doc_part).expect("doc part").root;
    let pict = crate::drawing::find_descendant_named(root, "pict").expect("pict");
    // In header part, textpath is treated as watermark and skipped.
    assert!(
        resolve_vml_pict_shape(
            pict,
            &hdr_part,
            Some(&pkg),
            DrawingResolveOptions::default()
        )
        .is_none()
    );
    // In body part, textpath resolves.
    assert!(
        resolve_vml_pict_shape(
            pict,
            &doc_part,
            Some(&pkg),
            DrawingResolveOptions::default()
        )
        .is_some()
    );

    let rr_layout = layout_vml_doc(
        r##"<w:p><w:r><w:pict><v:roundrect style="width:100pt;height:60pt" arcsize="32768f" fillcolor="#123456"/></w:pict></w:r></w:p>"##,
    );
    let rr_drawings = collect_page_drawings(&rr_layout);
    assert_eq!(rr_drawings.len(), 1);
    assert!(rr_drawings[0].vector_path.is_some());
}

#[test]
fn vml_dashstyle_arrow_and_spt_mapping_tables() {
    use super::{map_vml_arrow_kind, map_vml_dashstyle, map_vml_spt_to_warp};
    let expected_dashes = [
        ("solid", ShapeStrokeDash::Solid, None),
        (
            "shortdash",
            ShapeStrokeDash::Dash,
            Some(TextOutlineDash::SysDash),
        ),
        (
            "shortdot",
            ShapeStrokeDash::Dot,
            Some(TextOutlineDash::SysDot),
        ),
        (
            "shortdashdot",
            ShapeStrokeDash::DashDot,
            Some(TextOutlineDash::SysDashDot),
        ),
        (
            "shortdashdotdot",
            ShapeStrokeDash::DashDot,
            Some(TextOutlineDash::SysDashDotDot),
        ),
        ("dot", ShapeStrokeDash::Dot, Some(TextOutlineDash::Dot)),
        ("dash", ShapeStrokeDash::Dash, Some(TextOutlineDash::Dash)),
        (
            "longdash",
            ShapeStrokeDash::Dash,
            Some(TextOutlineDash::LgDash),
        ),
        (
            "dashdot",
            ShapeStrokeDash::DashDot,
            Some(TextOutlineDash::DashDot),
        ),
        (
            "longdashdot",
            ShapeStrokeDash::DashDot,
            Some(TextOutlineDash::LgDashDot),
        ),
        (
            "longdashdotdot",
            ShapeStrokeDash::DashDot,
            Some(TextOutlineDash::LgDashDotDot),
        ),
    ];
    for (name, sd, od) in expected_dashes {
        let mapped = map_vml_dashstyle(name, 2.0);
        assert_eq!(mapped.shape_dash, sd, "dashstyle {name}");
        assert_eq!(mapped.outline_dash, od, "outline dash {name}");
        assert!(mapped.custom_dash.is_none());
    }
    let custom = map_vml_dashstyle("3 1 1 1", 2.0);
    assert_eq!(custom.custom_dash, Some((vec![6.0, 2.0, 2.0, 2.0], 0.0)));

    for (raw, exp) in [
        ("block", Some("triangle")),
        ("classic", Some("stealth")),
        ("diamond", Some("diamond")),
        ("oval", Some("oval")),
        ("open", Some("open")),
        ("none", None),
    ] {
        assert_eq!(map_vml_arrow_kind(raw), exp);
    }

    assert_eq!(map_vml_spt_to_warp(136), Some(TextWarpPreset::Plain));
    assert_eq!(map_vml_spt_to_warp(145), Some(TextWarpPreset::ArchDown));
    assert_eq!(map_vml_spt_to_warp(174), Some(TextWarpPreset::CanUp));
}

#[test]
fn vml_tile_frame_grouped_content_and_hostile_shapes_resolve() {
    let tiny_png: Vec<u8> = vec![
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
        0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8,
        0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00,
        0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    let doc_xml = wrap_doc(
        r##"
            <w:p><w:r><w:pict>
                <v:polyline points="10pt,20pt,50pt,60pt,90pt,20pt" style="position:absolute" filled="f">
                    <v:stroke color="#223344" weight="3pt" linestyle="triple" endcap="square" joinstyle="miter" miterlimit="6" startarrow="block" endarrow="open"/>
                </v:polyline>
            </w:pict></w:r></w:p>
            <w:p><w:r><w:pict>
                <v:rect style="width:60pt;height:40pt;rotation:-30;flip:xy" stroked="f">
                    <v:fill type="tile" r:embed="rId3" opacity="0.7"/>
                    <v:textbox><w:txbxContent><w:p><w:r><w:t>Tiled</w:t></w:r></w:p></w:txbxContent></v:textbox>
                </v:rect>
            </w:pict></w:r></w:p>
            <w:p><w:r><w:pict>
                <v:oval style="width:60pt;height:40pt">
                    <v:fill type="frame" r:id="rId3"/>
                    <v:stroke on="f"/>
                </v:oval>
            </w:pict></w:r></w:p>
            <w:p><w:r><w:pict>
                <v:group style="width:160pt;height:80pt" coordsize="160,80">
                    <v:shape type="#_x0000_t145" o:spt="145" style="left:0;top:0;width:80;height:40" fillcolor="#0055AA">
                        <v:textpath string="GRP" style="font-family:Arial;font-size:18pt"/>
                    </v:shape>
                    <v:rect style="left:80;top:0;width:80;height:40" fillcolor="#EEEEEE">
                        <v:textbox><w:txbxContent><w:p><w:r><w:t>Box</w:t></w:r></w:p></w:txbxContent></v:textbox>
                    </v:rect>
                    <v:shape style="left:0;top:40;width:80;height:40" filled="f" stroked="f">
                        <v:imagedata r:id="rId3" cropleft="16384f"/>
                    </v:shape>
                </v:group>
            </w:pict></w:r></w:p>
            <w:p><w:r><w:pict>
                <v:shape style="width:50pt;height:50pt" path="xyz???" filled="f" stroked="f"/>
            </w:pict></w:r></w:p>
            <w:p><w:r><w:pict>
                <v:polyline points="10,20" style="width:50pt;height:50pt"/>
            </w:pict></w:r></w:p>
            <w:p><w:r><w:pict>
                <v:arc style="width:40pt;height:40pt" startAngle="NaN" endAngle="Infinity" strokecolor="#111111"/>
            </w:pict></w:r></w:p>
        "##,
    );
    let mut pkg = build_test_pkg(
        &doc_xml,
        &format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#),
        &format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#),
        None,
        None,
    );
    let doc_part = PartId::new("word/document.xml").expect("doc part");
    let img_part = PartId::new("word/media/tile.png").expect("tile part");
    let _ = ensure_raw_part(&mut pkg, img_part, "image/png", tiny_png);
    let rid = add_relationship(
        &mut pkg,
        Some(&doc_part),
        REL_TYPE_IMAGE,
        "media/tile.png",
        TargetMode::Internal,
    )
    .expect("add tile rel");
    assert_eq!(rid, "rId3");
    let layout = layout_document_full(&pkg, &bundled_measurer(), None, &LayoutOptions::default())
        .expect("layout edge cases");
    let drawings = collect_page_drawings(&layout);
    // Hostile shapes (unfilled+unstroked invalid path, 1-point polyline) are skipped; remaining 5 resolve.
    assert_eq!(drawings.len(), 5);

    let poly = &drawings[0];
    let p_ex = poly.style_extras.as_ref().expect("poly extras");
    assert_eq!(p_ex.stroke_compound, TextOutlineCompound::Triple);
    assert_eq!(p_ex.stroke_cap, TextOutlineCap::Square);
    assert_eq!(p_ex.stroke_join, TextOutlineJoin::Miter { limit: 6.0 });
    assert_eq!(p_ex.arrowheads.len(), 2);

    let tiled = &drawings[1];
    assert!((tiled.rotation_deg - 330.0).abs() < 0.1);
    assert!(tiled.flip_h && tiled.flip_v);
    assert!(!tiled.textbox_blocks.is_empty());
    assert!(matches!(
        tiled.shape_fill.as_deref(),
        Some(ShapeFill::Blip { tile: true, .. })
    ));

    let framed = &drawings[2];
    assert!(framed.stroke_color.is_none());
    assert!(matches!(
        framed.shape_fill.as_deref(),
        Some(ShapeFill::Blip { tile: false, .. })
    ));

    let grp = &drawings[3];
    assert_eq!(grp.diagram_shapes.len(), 3);
    assert_eq!(
        grp.diagram_shapes[0].text_warp.as_ref().map(|w| w.preset),
        Some(TextWarpPreset::ArchDown)
    );
    assert!(
        !grp.diagram_shapes[1]
            .style_extras
            .as_ref()
            .expect("grp box extras")
            .composite_textbox_blocks
            .is_empty()
    );
    let img = grp.diagram_shapes[2].image.as_ref().expect("grp image");
    assert!((img.crop.left - 0.25).abs() < 1e-4);
}

#[test]
fn vml_path_multi_contour_subpaths_preserve_nf_ns_and_hole_contours() {
    let env = VmlFormulaEnv::build(
        vec![0.0; 10],
        None,
        (100.0, 100.0),
        (0.0, 0.0),
        100.0,
        100.0,
        1.0,
    );
    let rect = Rect::new(0.0, 0.0, 100.0, 100.0);

    // 1. `nf` before two `m` contours inside a single `e`-delimited subpath
    let subs_nf_lead = parse_vml_path(
        "nf m0,0 l100,0 l100,100 x m20,20 l80,20 l80,80 x e",
        &env,
        (0.0, 0.0),
        (100.0, 100.0),
        rect,
    );
    assert_eq!(subs_nf_lead.len(), 1);
    assert_eq!(subs_nf_lead[0].fill_mode, ShapePathFillMode::None);
    let move_count = subs_nf_lead[0]
        .path
        .elements()
        .iter()
        .filter(|e| matches!(e, PathEl::MoveTo(_)))
        .count();
    assert_eq!(move_count, 2);

    // 2. Closed outer + inner hole contour with trailing `nf` before `e`
    let subs_hole_trail = parse_vml_path(
        "m0,0 l100,0 l100,100 l0,100 x m20,20 l20,80 l80,80 l80,20 x nf e",
        &env,
        (0.0, 0.0),
        (100.0, 100.0),
        rect,
    );
    assert_eq!(subs_hole_trail.len(), 1);
    assert_eq!(subs_hole_trail[0].fill_mode, ShapePathFillMode::None);
    let hole_moves = subs_hole_trail[0]
        .path
        .elements()
        .iter()
        .filter(|e| matches!(e, PathEl::MoveTo(_)))
        .count();
    let hole_closes = subs_hole_trail[0]
        .path
        .elements()
        .iter()
        .filter(|e| matches!(e, PathEl::ClosePath))
        .count();
    assert_eq!(hole_moves, 2);
    assert_eq!(hole_closes, 2);

    // 3. Multi-contour `ns` subpath preserves `!stroke` across two `m` contours before `e`
    let subs_ns_multi = parse_vml_path(
        "m0,0 l100,0 l100,100 x m20,20 l80,20 l80,80 x ns e",
        &env,
        (0.0, 0.0),
        (100.0, 100.0),
        rect,
    );
    assert_eq!(subs_ns_multi.len(), 1);
    assert!(!subs_ns_multi[0].stroke);
    let ns_moves = subs_ns_multi[0]
        .path
        .elements()
        .iter()
        .filter(|e| matches!(e, PathEl::MoveTo(_)))
        .count();
    assert_eq!(ns_moves, 2);
}

#[test]
fn vml_wrap_style_css_does_not_enable_page_wrap_and_rotated_group_image_preserves_unrotated_rect() {
    let tiny_png: Vec<u8> = vec![
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
        0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8,
        0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00,
        0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    let doc_xml = wrap_doc(
        r##"
            <w:p><w:r><w:pict>
                <v:rect id="CssWrapOnly" style="position:absolute;width:80pt;height:40pt;mso-wrap-style:square" fillcolor="#AABBCC"/>
            </w:pict></w:r></w:p>
            <w:p><w:r><w:pict>
                <v:rect id="W10Wrap" style="position:absolute;width:80pt;height:40pt" fillcolor="#AABBCC">
                    <w10:wrap type="square"/>
                </v:rect>
            </w:pict></w:r></w:p>
            <w:p><w:r><w:pict>
                <v:group style="width:120pt;height:80pt" coordsize="120,80">
                    <v:shape style="left:20;top:20;width:40;height:20;rotation:45" fillcolor="#DDEEFF" strokecolor="#112233">
                        <v:imagedata r:id="rId3"/>
                    </v:shape>
                </v:group>
            </w:pict></w:r></w:p>
        "##,
    );
    let mut pkg = build_test_pkg(
        &doc_xml,
        &format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#),
        &format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#),
        None,
        None,
    );
    let doc_part = PartId::new("word/document.xml").expect("doc part");
    let img_part = PartId::new("word/media/img.png").expect("img part");
    let _ = ensure_raw_part(&mut pkg, img_part, "image/png", tiny_png);
    let rid = add_relationship(
        &mut pkg,
        Some(&doc_part),
        REL_TYPE_IMAGE,
        "media/img.png",
        TargetMode::Internal,
    )
    .expect("add img rel");
    assert_eq!(rid, "rId3");

    let root = &pkg.part(&doc_part).expect("doc").root;
    let mut picts = Vec::new();
    let mut stack = vec![root];
    while let Some(el) = stack.pop() {
        if el.local_name.as_ref() == "pict" {
            picts.push(el);
        } else {
            for ch in el.children.iter().rev() {
                if let rocx_store::OoxmlNode::Element(ce) = ch {
                    stack.push(ce);
                }
            }
        }
    }
    assert_eq!(picts.len(), 3);
    let r0 = resolve_vml_pict_shape(
        picts[0],
        &doc_part,
        Some(&pkg),
        DrawingResolveOptions::default(),
    )
    .unwrap();
    assert_eq!(r0.wrap_kind, crate::drawing::DrawingWrapKind::None);
    let r1 = resolve_vml_pict_shape(
        picts[1],
        &doc_part,
        Some(&pkg),
        DrawingResolveOptions::default(),
    )
    .unwrap();
    assert_eq!(r1.wrap_kind, crate::drawing::DrawingWrapKind::Square);
    let r2 = resolve_vml_pict_shape(
        picts[2],
        &doc_part,
        Some(&pkg),
        DrawingResolveOptions::default(),
    )
    .unwrap();
    let ds = &r2.drawing.diagram_shapes[0];
    let img = ds.image.as_ref().expect("grouped image");
    let ir = img.unrotated_image_rect.expect("unrotated_image_rect");
    assert!((ir.width() - 40.0).abs() < 1e-4);
    assert!((ir.height() - 20.0).abs() < 1e-4);
    assert!(ds.rect.width() > 42.0, "shape.rect holds rotated AABB");
}
