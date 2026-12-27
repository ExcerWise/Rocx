use rocx_contracts::{ImportWarningKind, PartId, ResourceLimits};

use crate::errors::WarningCollector;
use crate::namespaces::{PIC_NS, WML_NS, WP_NS};
use crate::tree::classify::build_ooxml_part;
use crate::tree::node::{NodeKind, OoxmlNode};
use crate::xml::read_xml_bounded;

fn collect_by_local(node: &OoxmlNode, local: &str, out: &mut Vec<NodeKind>) {
    if let OoxmlNode::Element(elem) = node {
        if elem.local_name.as_ref() == local {
            out.push(elem.kind);
        }
        for child in &elem.children {
            collect_by_local(child, local, out);
        }
    }
}

#[test]
fn demotes_invalid_known_nodes_and_repairs_structure() {
    let mut line_tos = String::new();
    for i in 0..515 {
        line_tos.push_str(&format!(r#"<wp:lineTo x="{i}" y="{i}"/>"#));
    }
    let xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="{PIC_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
              <w:body>
                <w:p>
                  <w:r><w:fldChar/></w:r>
                  <w:r><w:t xml:space="preserve">  hi  </w:t></w:r>
                  <w:r><w:drawing><wp:anchor distT="0" distB="0" distL="0" distR="0" simplePos="0" relativeHeight="1" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/><wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV><wp:extent cx="100" cy="100"/><wp:wrapTight wrapText="bothSides"><wp:wrapPolygon edited="0"><wp:start x="0" y="0"/>{line_tos}</wp:wrapPolygon></wp:wrapTight><wp:docPr id="1" name="P"/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="a"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId1"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic></wp:anchor></w:drawing></w:r>
                </w:p>
                <w:p><w:r><w:t>outer</w:t></w:r><w:p><w:r><w:t>inner</w:t></w:r></w:p></w:p>
                <w:tbl><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
              </w:body>
            </w:document>"#
    );
    let raw = read_xml_bounded(xml.as_bytes(), &ResourceLimits::DEFAULT).expect("xml");
    let mut warnings = WarningCollector::new(100);
    let part = build_ooxml_part(
        PartId::new("word/document.xml").unwrap(),
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml",
        &raw,
        &mut warnings,
    )
    .expect("build part");

    let root_node = OoxmlNode::Element(part.root.clone());
    let mut fld_kinds = Vec::new();
    collect_by_local(&root_node, "fldChar", &mut fld_kinds);
    assert_eq!(fld_kinds, vec![NodeKind::Generic]);

    let mut drawing_kinds = Vec::new();
    collect_by_local(&root_node, "drawing", &mut drawing_kinds);
    collect_by_local(&root_node, "pic", &mut drawing_kinds);
    assert_eq!(drawing_kinds, vec![NodeKind::Generic, NodeKind::Generic]);

    let body = part.root.children[0].as_element().expect("body");
    assert_eq!(body.kind, NodeKind::Body);
    assert_eq!(
        body.children.last().and_then(OoxmlNode::kind),
        Some(NodeKind::Paragraph)
    );
    assert!(
        warnings
            .into_warnings()
            .iter()
            .any(|w| w.kind == ImportWarningKind::Repair)
    );
}

#[test]
fn enforces_flatten_and_merge_caps_and_repairs_runs_rows_and_property_order() {
    use crate::tree::validate::validate_part;

    // 1) Flatten nested paragraphs up to MAX_FLATTEN_DEPTH = 8; depth 9 stays Generic.
    // Outer wrapper layers carry invalid xml:space so only the outer valid w:p attempts
    // the multi-level flatten, while the innermost w:p is typed Paragraph.
    let mut depth8 = String::from("<w:p><w:r><w:t>deep</w:t></w:r></w:p>");
    for _ in 0..7 {
        depth8 = format!(r#"<w:p xml:space="bogus">{depth8}</w:p>"#);
    }
    let mut depth9 = String::from("<w:p><w:r><w:t>too-deep</w:t></w:r></w:p>");
    for _ in 0..8 {
        depth9 = format!(r#"<w:p xml:space="bogus">{depth9}</w:p>"#);
    }
    let xml_caps = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>{depth8}</w:p>
                <w:p>{depth9}</w:p>
            </w:body></w:document>"#
    );
    let raw = read_xml_bounded(xml_caps.as_bytes(), &ResourceLimits::DEFAULT).expect("xml");
    let mut w = WarningCollector::new(200);
    let part = build_ooxml_part(
        PartId::new("word/document.xml").unwrap(),
        "application/xml",
        &raw,
        &mut w,
    )
    .expect("build");
    validate_part(&part).expect("valid");
    let body = part.root.children[0].as_element().unwrap();
    assert_eq!(body.children.len(), 3);
    let flat_p = body.children[0].as_element().unwrap();
    assert_eq!(flat_p.kind, NodeKind::Paragraph);
    assert_eq!(flat_p.children[0].kind(), Some(NodeKind::Run));
    assert_eq!(body.children[1].kind(), Some(NodeKind::Paragraph));
    let unflattened_p = body.children[2].as_element().unwrap();
    assert!(unflattened_p.children[0].as_element().unwrap().is_wml("p"));
    assert_eq!(unflattened_p.children[0].kind(), Some(NodeKind::Generic));

    // 2) >32 leading w:pPr stops merging past MAX_MERGED_PROPERTIES = 32;
    //    broken run (w:t with w:br, w:ins inside w:r, late w:rPr) repairs cleanly;
    //    stray w:p in w:tr moves into next typed w:tc; out-of-order w:pPr sorts into schema order.
    let many_ppr = "<w:pPr><w:jc w:val=\"center\"/></w:pPr>".repeat(33);
    let xml_repairs = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>{many_ppr}<w:r><w:t>capped</w:t></w:r></w:p>
                <w:p><w:pPr><w:jc w:val="right"/><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>A<w:br/>B</w:t><w:rPr><w:b/></w:rPr><w:t>C</w:t></w:r></w:p>
                <w:tbl><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:p><w:r><w:t>stray</w:t></w:r></w:p><w:tc><w:p><w:r><w:t>cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                <w:p/>
            </w:body></w:document>"#
    );
    let raw2 = read_xml_bounded(xml_repairs.as_bytes(), &ResourceLimits::DEFAULT).expect("xml");
    let part2 = build_ooxml_part(
        PartId::new("word/document.xml").unwrap(),
        "application/xml",
        &raw2,
        &mut w,
    )
    .expect("build");
    validate_part(&part2).expect("valid after repairs");

    let body2 = part2.root.children[0].as_element().unwrap();
    let capped_p = body2.children[0].as_element().unwrap();
    assert_eq!(capped_p.kind, NodeKind::Paragraph);
    assert_eq!(capped_p.children.len(), 34);
    assert_eq!(
        capped_p.children[0].kind(),
        Some(NodeKind::ParagraphProperties)
    );
    assert!(
        capped_p.children[1..33]
            .iter()
            .all(|c| c.kind() == Some(NodeKind::Generic))
    );

    let ordered_p = body2.children[1].as_element().unwrap();
    let p_pr = ordered_p.children[0].as_element().unwrap();
    assert_eq!(
        p_pr.children[0].as_element().unwrap().local_name.as_ref(),
        "pStyle"
    );
    assert_eq!(
        p_pr.children[1].as_element().unwrap().local_name.as_ref(),
        "jc"
    );
    assert_eq!(ordered_p.children[1].kind(), Some(NodeKind::Run));
    assert_eq!(ordered_p.children[2].kind(), Some(NodeKind::Run));

    let tbl = body2.children[2].as_element().unwrap();
    let tr = tbl.children[1].as_element().unwrap();
    assert_eq!(tr.children.len(), 1);
    let tc = tr.children[0].as_element().unwrap();
    assert_eq!(tc.children.len(), 2);
}

#[test]
fn preserves_footnote_table_and_floating_only_body_and_lifted_table_schema() {
    use crate::tree::validate::validate_part;

    // 1) Footnote ending in a table must not receive a synthetic trailing w:p.
    let fn_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:id="1"><w:tbl><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>FN</w:t></w:r></w:p></w:tc></w:tr></w:tbl></w:footnote></w:footnotes>"#
    );
    let fn_raw = read_xml_bounded(fn_xml.as_bytes(), &ResourceLimits::DEFAULT).unwrap();
    let mut w = WarningCollector::new(50);
    let fn_part = build_ooxml_part(
        PartId::new("word/footnotes.xml").unwrap(),
        "application/xml",
        &fn_raw,
        &mut w,
    )
    .unwrap();
    let footnote = fn_part.root.children[0].as_element().unwrap();
    assert_eq!(footnote.children.len(), 1);
    assert_eq!(footnote.children[0].kind(), Some(NodeKind::Table));

    // 2) Body whose sole block is a floating table (w:tblpPr) must not get a trailing w:p.
    let float_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:tbl><w:tblPr><w:tblpPr w:vertAnchor="page" w:tblpY="1000"/></w:tblPr><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>F</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:sectPr/></w:body></w:document>"#
    );
    let float_raw = read_xml_bounded(float_xml.as_bytes(), &ResourceLimits::DEFAULT).unwrap();
    let float_part = build_ooxml_part(
        PartId::new("word/document.xml").unwrap(),
        "application/xml",
        &float_raw,
        &mut w,
    )
    .unwrap();
    let fbody = float_part.root.children[0].as_element().unwrap();
    assert_eq!(fbody.children.len(), 2);
    assert_eq!(fbody.children[0].kind(), Some(NodeKind::Table));

    // 3) Lifted malformed w:tbl inside w:p receives w:tblPr + w:tblGrid before w:tr.
    let nested_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:tbl><w:tr><w:tc><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc></w:tr></w:tbl></w:p><w:p/></w:body></w:document>"#
    );
    let nested_raw = read_xml_bounded(nested_xml.as_bytes(), &ResourceLimits::DEFAULT).unwrap();
    let nested_part = build_ooxml_part(
        PartId::new("word/document.xml").unwrap(),
        "application/xml",
        &nested_raw,
        &mut w,
    )
    .unwrap();
    validate_part(&nested_part).expect("lifted table valid");
    let nbody = nested_part.root.children[0].as_element().unwrap();
    let lifted = nbody.children[0].as_element().unwrap();
    assert_eq!(lifted.kind, NodeKind::Table);
    assert_eq!(lifted.children[0].kind(), Some(NodeKind::TableProperties));
    assert_eq!(lifted.children[1].kind(), Some(NodeKind::TableGrid));
    assert_eq!(lifted.children[2].kind(), Some(NodeKind::TableRow));
}

#[test]
fn tbl_pr_preserves_tblp_before_tbl_style_and_sorts_normal_tbl_pr() {
    let mut w = WarningCollector::new(64);
    let preserve_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:tbl><w:tblPr><w:tblpPr w:vertAnchor="page" w:tblpY="10261"/><w:tblStyle w:val="TableGrid"/><w:tblW w:w="5000" w:type="pct"/></w:tblPr><w:tblGrid><w:gridCol w:w="1000"/></w:tblGrid><w:tr><w:tc><w:p/></w:tc></w:tr></w:tbl></w:body></w:document>"#
    );
    let preserve_raw = read_xml_bounded(preserve_xml.as_bytes(), &ResourceLimits::DEFAULT).unwrap();
    let preserve_part = build_ooxml_part(
        PartId::new("word/document.xml").unwrap(),
        "application/xml",
        &preserve_raw,
        &mut w,
    )
    .unwrap();
    assert!(
        !w.into_warnings()
            .iter()
            .any(|item| item.message.contains("reordered w:tblPr"))
    );
    let pbody = preserve_part.root.children[0].as_element().unwrap();
    let ptbl = pbody.children[0].as_element().unwrap();
    let ptbl_pr = ptbl.children[0].as_element().unwrap();
    let read_names: Vec<&str> = ptbl_pr
        .children
        .iter()
        .filter_map(|n| n.as_element().map(|e| e.local_name.as_ref()))
        .collect();
    assert_eq!(read_names, vec!["tblpPr", "tblStyle", "tblW"]);
    let ser_ordered = super::serialized_property_order(ptbl_pr, ptbl_pr.children.to_vec());
    let ser_names: Vec<&str> = ser_ordered
        .iter()
        .filter_map(|n| n.as_element().map(|e| e.local_name.as_ref()))
        .collect();
    assert_eq!(ser_names, vec!["tblpPr", "tblStyle", "tblW"]);

    let mut w2 = WarningCollector::new(64);
    let sort_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:tbl><w:tblPr><w:tblW w:w="5000" w:type="pct"/><w:tblStyle w:val="TableGrid"/></w:tblPr><w:tblGrid><w:gridCol w:w="1000"/></w:tblGrid><w:tr><w:tc><w:p/></w:tc></w:tr></w:tbl></w:body></w:document>"#
    );
    let sort_raw = read_xml_bounded(sort_xml.as_bytes(), &ResourceLimits::DEFAULT).unwrap();
    let sort_part = build_ooxml_part(
        PartId::new("word/document.xml").unwrap(),
        "application/xml",
        &sort_raw,
        &mut w2,
    )
    .unwrap();
    let sbody = sort_part.root.children[0].as_element().unwrap();
    let stbl = sbody.children[0].as_element().unwrap();
    let stbl_pr = stbl.children[0].as_element().unwrap();
    let sorted_names: Vec<&str> = stbl_pr
        .children
        .iter()
        .filter_map(|n| n.as_element().map(|e| e.local_name.as_ref()))
        .collect();
    assert_eq!(sorted_names, vec!["tblStyle", "tblW"]);
}

#[test]
fn repairs_rpr_w14_unmodeled_extensions_cell_margins_and_borders_in_schema_order() {
    use crate::namespaces::W14_NS;

    let child_names = |elem: &crate::tree::node::OoxmlElement| -> Vec<String> {
        elem.children
            .iter()
            .filter_map(|n| {
                n.as_element()
                    .map(|e| format!("{}:{}", e.namespace.as_str(), e.local_name))
            })
            .collect()
    };

    // Out-of-order rPr with w14:textOutline, unmodeled w15:unknownExt, and trailing w:rPrChange
    let xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}" xmlns:w15="http://schemas.microsoft.com/office/word/2012/wordml"><w:body><w:p><w:r><w:rPr><w:rFonts w:ascii="SimSun"/><w:sz w:val="44"/><w:szCs w:val="44"/><w14:textOutline w14:w="6350"/><w15:unknownExt/><w:spacing w:val="-9"/><w:rPrChange w:id="1" w:author="A"><w:rPr/></w:rPrChange></w:rPr><w:t>X</w:t></w:r></w:p><w:tbl><w:tblPr><w:tblCellMar><w:left w:w="0" w:type="dxa"/><w:right w:w="0" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:top w:w="0" w:type="dxa"/></w:tblCellMar></w:tblPr><w:tblGrid><w:gridCol w:w="1000"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:tcBorders><w:bottom w:val="single"/><w:top w:val="single"/><w:tl2br w:val="single"/><w:left w:val="single"/></w:tcBorders><w:tcMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/></w:tcMar></w:tcPr><w:p/></w:tc></w:tr></w:tbl></w:body></w:document>"#
    );
    let raw = read_xml_bounded(xml.as_bytes(), &ResourceLimits::DEFAULT).unwrap();
    let mut w = WarningCollector::new(64);
    let part = build_ooxml_part(
        PartId::new("word/document.xml").unwrap(),
        "application/xml",
        &raw,
        &mut w,
    )
    .unwrap();
    let warns = w.into_warnings();
    assert!(
        warns
            .iter()
            .any(|item| item.message.contains("reordered w:rPr"))
    );
    assert!(
        warns
            .iter()
            .any(|item| item.message.contains("reordered w:tblCellMar"))
    );
    assert!(
        warns
            .iter()
            .any(|item| item.message.contains("reordered w:tcBorders"))
    );
    assert!(
        !warns
            .iter()
            .any(|item| item.message.contains("reordered w:tcMar"))
    );

    let body = part.root.children[0].as_element().unwrap();
    let rpr = body.children[0].as_element().unwrap().children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap();
    assert_eq!(
        child_names(rpr),
        vec![
            format!("{WML_NS}:rFonts"),
            format!("{WML_NS}:spacing"),
            format!("{WML_NS}:sz"),
            format!("{WML_NS}:szCs"),
            format!("{W14_NS}:textOutline"),
            "http://schemas.microsoft.com/office/word/2012/wordml:unknownExt".to_owned(),
            format!("{WML_NS}:rPrChange"),
        ]
    );

    let tbl = body.children[1].as_element().unwrap();
    let tbl_mar = tbl.children[0].as_element().unwrap().children[0]
        .as_element()
        .unwrap();
    assert_eq!(
        child_names(tbl_mar),
        vec![
            format!("{WML_NS}:top"),
            format!("{WML_NS}:left"),
            format!("{WML_NS}:bottom"),
            format!("{WML_NS}:right"),
        ]
    );

    let tc_pr = tbl.children[2].as_element().unwrap().children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap();
    let tc_borders = tc_pr.children[0].as_element().unwrap();
    assert_eq!(
        child_names(tc_borders),
        vec![
            format!("{WML_NS}:top"),
            format!("{WML_NS}:left"),
            format!("{WML_NS}:bottom"),
            format!("{WML_NS}:tl2br"),
        ]
    );
    // Check serialized_property_order path mirrors repair on cell margins & borders too.
    let ser_borders = super::serialized_property_order(tc_borders, tc_borders.children.to_vec());
    assert_eq!(ser_borders.len(), 4);
}

#[test]
fn repairs_out_of_order_ruby_pr_into_schema_sequence() {
    let child_names = |el: &super::OoxmlElement| -> Vec<String> {
        el.children
            .iter()
            .filter_map(|c| {
                c.as_element()
                    .map(|e| format!("{}:{}", e.namespace.as_str(), e.local_name))
            })
            .collect()
    };
    let xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:ruby><w:rubyPr><w:lid w:val="ja-JP"/><w:hpsBaseText w:val="20"/><w:hpsRaise w:val="18"/><w:hps w:val="10"/><w:rubyAlign w:val="center"/></w:rubyPr><w:rt><w:r><w:t>rt</w:t></w:r></w:rt><w:rubyBase><w:r><w:t>base</w:t></w:r></w:rubyBase></w:ruby></w:r></w:p></w:body></w:document>"#
    );
    let raw = read_xml_bounded(xml.as_bytes(), &ResourceLimits::DEFAULT).unwrap();
    let mut w = WarningCollector::new(32);
    let part = build_ooxml_part(
        PartId::new("word/document.xml").unwrap(),
        "application/xml",
        &raw,
        &mut w,
    )
    .unwrap();
    let warns = w.into_warnings();
    assert!(
        warns
            .iter()
            .any(|item| item.message.contains("reordered w:rubyPr"))
    );

    let ruby = part.root.children[0].as_element().unwrap().children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap();
    let ruby_pr = ruby.children[0].as_element().unwrap();
    let expected = vec![
        format!("{WML_NS}:rubyAlign"),
        format!("{WML_NS}:hps"),
        format!("{WML_NS}:hpsRaise"),
        format!("{WML_NS}:hpsBaseText"),
        format!("{WML_NS}:lid"),
    ];
    assert_eq!(child_names(ruby_pr), expected);
    let ser_ordered =
        super::serialized_property_order(ruby_pr, ruby_pr.children.iter().rev().cloned().collect());
    let ser_names: Vec<String> = ser_ordered
        .iter()
        .filter_map(|c| {
            c.as_element()
                .map(|e| format!("{}:{}", e.namespace.as_str(), e.local_name))
        })
        .collect();
    assert_eq!(ser_names, expected);
}

#[test]
fn nested_run_with_malformed_rpr_does_not_emit_duplicate_rpr() {
    let xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:rPr><w:sz w:val="13"/></w:rPr><w:r><w:rPr><w:sz w:val="13"/><w:fldChar w:fldCharType="begin"/></w:rPr></w:r></w:r></w:p></w:body></w:document>"#
    );
    let raw = read_xml_bounded(xml.as_bytes(), &ResourceLimits::DEFAULT).expect("raw xml");
    let mut warnings = WarningCollector::new(64);
    let part = build_ooxml_part(
        PartId::new("word/document.xml").unwrap(),
        "application/xml",
        &raw,
        &mut warnings,
    )
    .expect("build part");

    let serialized = crate::serialize::serialize_ooxml_part(&part).expect("serialize");
    let out = std::str::from_utf8(&serialized).expect("utf8");
    assert!(!out.contains("</w:rPr><w:rPr>"), "duplicate w:rPr in {out}");
    assert!(
        !warnings
            .into_warnings()
            .iter()
            .any(|w| w.message.contains("repaired malformed w:r structure"))
    );

    let body = part.root.children[0].as_element().expect("body");
    let para = body.children[0].as_element().expect("p");
    let outer_run = para.children[0].as_element().expect("r");
    assert_eq!(outer_run.children.len(), 2);
    assert_eq!(outer_run.children[0].kind(), Some(NodeKind::RunProperties));
    let inner_run = outer_run.children[1].as_element().expect("inner r");
    assert_eq!(inner_run.kind, NodeKind::Generic);
}

#[test]
fn nested_w_body_stays_generic_and_outer_body_remains_typed_without_synthetic_p() {
    let xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:tbl><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:p/></w:tc></w:tr></w:tbl><w:sectPr/><w:body><w:tbl><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:p/></w:tc></w:tr></w:tbl><w:sectPr/></w:body></w:body></w:document>"#
    );
    let raw = read_xml_bounded(xml.as_bytes(), &ResourceLimits::DEFAULT).expect("raw xml");
    let mut warnings = WarningCollector::new(64);
    let part = build_ooxml_part(
        PartId::new("word/document.xml").unwrap(),
        "application/xml",
        &raw,
        &mut warnings,
    )
    .expect("build part");

    assert_eq!(part.root.kind, NodeKind::Document);
    let outer_body = part.root.children[0].as_element().expect("outer body");
    assert_eq!(outer_body.kind, NodeKind::Body);
    assert!(
        !outer_body
            .children
            .iter()
            .any(|c| c.kind() == Some(NodeKind::Paragraph))
    );

    let inner_body = outer_body
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("body")))
        .expect("inner body");
    assert_eq!(inner_body.kind, NodeKind::Generic);
    assert!(
        !inner_body
            .children
            .iter()
            .any(|c| c.kind() == Some(NodeKind::Paragraph))
    );
    assert!(
        !warnings
            .into_warnings()
            .iter()
            .any(|w| w.message.contains("appended trailing empty w:p"))
    );
}
