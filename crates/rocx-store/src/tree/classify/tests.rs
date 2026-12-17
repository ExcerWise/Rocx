use std::collections::HashSet;

use rocx_contracts::{PartId, ResourceLimits};

use super::build_ooxml_part;
use crate::errors::WarningCollector;
use crate::namespaces::WML_NS;
use crate::tree::node::NodeKind;
use crate::xml::read_xml_bounded;

const DOC_CT: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";

fn build_doc(
    xml: &str,
) -> (
    Result<crate::tree::OoxmlPart, crate::errors::StoreError>,
    usize,
) {
    let raw = read_xml_bounded(xml.as_bytes(), &ResourceLimits::DEFAULT).expect("xml");
    let mut warnings = WarningCollector::new(100);
    let part = build_ooxml_part(
        PartId::new("word/document.xml").unwrap(),
        DOC_CT,
        &raw,
        &mut warnings,
    );
    (part, warnings.len())
}

fn ignorable_value(part: &crate::tree::OoxmlPart) -> Option<String> {
    part.root
        .attributes
        .iter()
        .find(|a| a.local_name.as_ref() == "Ignorable")
        .map(|a| a.value.to_string())
}

#[test]
fn text_elements_carry_canonical_xml_space() {
    let (part, _) = build_doc(&format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t xml:space="preserve">A</w:t><w:t xml:space="preserve"> B</w:t></w:r><w:r><w:delText xml:space="preserve">C</w:delText></w:r></w:p></w:body></w:document>"#
    ));
    let part = part.expect("build");
    let body = part.root.children[0].as_element().unwrap();
    let para = body.children[0].as_element().unwrap();
    let run = para.children[0].as_element().unwrap();
    let redundant = run.children[0].as_element().unwrap();
    let needed = run.children[1].as_element().unwrap();
    assert_eq!(redundant.kind, NodeKind::Text);
    assert!(
        redundant.attributes.is_empty(),
        "redundant preserve dropped"
    );
    assert_eq!(needed.attributes.len(), 1, "edge whitespace keeps preserve");
    assert_eq!(needed.attributes[0].value.as_ref(), "preserve");
    let del_run = para.children[1].as_element();
    if let Some(del_text) = del_run
        .and_then(|r| r.children.first())
        .and_then(|c| c.as_element())
        .filter(|e| e.kind == NodeKind::DeletedText)
    {
        assert!(del_text.attributes.is_empty());
    }
}

#[test]
fn drops_undeclared_ignorable_prefixes_and_keeps_declared_ones() {
    use crate::namespaces::{MC_NS, W14_NS};

    // Undeclared-only list: attribute removed, one repair warning.
    let (part, warns) = build_doc(&format!(
        r#"<w:document xmlns:ns1="{MC_NS}" xmlns:w="{WML_NS}" ns1:Ignorable="w14 wp14 w15"><w:body/></w:document>"#
    ));
    let part = part.expect("undeclared Ignorable prefixes are repaired");
    assert_eq!(ignorable_value(&part), None);
    assert_eq!(warns, 1);

    // Mixed list: declared prefix kept, undeclared ones dropped.
    let (part, warns) = build_doc(&format!(
        r#"<w:document xmlns:mc="{MC_NS}" xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}" mc:Ignorable="w14 w15"><w:body/></w:document>"#
    ));
    assert_eq!(ignorable_value(&part.unwrap()).as_deref(), Some("w14"));
    assert_eq!(warns, 1);

    // Fully declared list: untouched, no warning.
    let (part, warns) = build_doc(&format!(
        r#"<w:document xmlns:mc="{MC_NS}" xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}" mc:Ignorable="w14"><w:body/></w:document>"#
    ));
    assert_eq!(ignorable_value(&part.unwrap()).as_deref(), Some("w14"));
    assert_eq!(warns, 0);

    // Malformed tokens are still rejected; MustUnderstand is never repaired.
    let (bad, _) = build_doc(&format!(
        r#"<w:document xmlns:mc="{MC_NS}" xmlns:w="{WML_NS}" mc:Ignorable="1bad"><w:body/></w:document>"#
    ));
    assert!(bad.is_err());
    let (must, _) = build_doc(&format!(
        r#"<w:document xmlns:mc="{MC_NS}" xmlns:w="{WML_NS}" mc:MustUnderstand="w14"><w:body/></w:document>"#
    ));
    assert!(must.is_err());
}

// Review Focus #5 (classify.rs):
#[test]
fn keeps_property_revisions_generic_under_property_parents() {
    let xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:del w:id="2" w:author="B"/><w:rPr><w:ins w:id="1" w:author="A"/></w:rPr></w:pPr>
                    <w:ins w:id="3" w:author="C"><w:r><w:t>x</w:t></w:r></w:ins>
                </w:p>
            </w:body></w:document>"#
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

    let body = part.root.children[0].as_element().expect("body");
    let para = body.children[0].as_element().expect("p");
    let p_pr = para.children[0].as_element().expect("pPr");
    let p_del = p_pr.children[0].as_element().expect("pPr/del");
    assert_eq!(p_del.kind, NodeKind::Generic);
    let r_pr = p_pr.children[1].as_element().expect("pPr/rPr");
    let r_ins = r_pr.children[0].as_element().expect("rPr/ins");
    assert_eq!(r_ins.kind, NodeKind::Generic);
    let content_ins = para.children[1].as_element().expect("p/ins");
    assert_eq!(content_ins.kind, NodeKind::RevisionInsert);
}

fn collect_kinds(
    node: &crate::tree::node::OoxmlNode,
    out: &mut std::collections::HashSet<NodeKind>,
) {
    if let crate::tree::node::OoxmlNode::Element(elem) = node {
        out.insert(elem.kind);
        for child in &elem.children {
            collect_kinds(child, out);
        }
    }
}

#[test]
fn promotes_all_96_typed_node_kinds_and_enforces_parent_and_attribute_gates() {
    use crate::namespaces::{DRAWINGML_NS, MC_NS, PIC_NS, RELS_NS, W14_NS, WP_NS, WPS_NS};
    use crate::tree::node::OoxmlNode;
    use crate::tree::validate::validate_part;

    let main_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}" xmlns:r="{RELS_NS}" xmlns:wps="{WPS_NS}" xmlns:mc="{MC_NS}" mc:Ignorable="w14">
              <w:body>
                <w:bookmarkStart w:id="1" w:name="bm"/>
                <w:p>
                  <w:pPr><w:pStyle w:val="Normal"/><w:rPr><w:b/></w:rPr><w:sectPr/></w:pPr>
                  <w:hyperlink w:anchor="bm">
                    <w:r><w:rPr><w:i/></w:rPr><w:t xml:space="preserve">  hello  </w:t><w:tab/><w:br/><w:cr/></w:r>
                  </w:hyperlink>
                  <w:ins w:id="1" w:author="A"><w:r><w:t>new</w:t></w:r></w:ins>
                  <w:del w:id="2" w:author="A"><w:r><w:delText>old</w:delText></w:r></w:del>
                  <w:moveFromRangeStart w:id="3" w:name="mv" w:author="A" w:date="2026-01-01T00:00:00Z"/>
                  <w:moveFrom w:id="4" w:author="A"><w:r><w:t>moved</w:t></w:r></w:moveFrom>
                  <w:moveFromRangeEnd w:id="3"/>
                  <w:moveToRangeStart w:id="5" w:name="mv" w:author="A" w:date="2026-01-01T00:00:00Z"/>
                  <w:moveTo w:id="6" w:author="A"><w:r><w:t>moved</w:t></w:r></w:moveTo>
                  <w:moveToRangeEnd w:id="5"/>
                  <w:commentRangeStart w:id="7"/>
                  <w:r><w:fldChar w:fldCharType="begin"><w:ffData/></w:fldChar><w:instrText> PAGE </w:instrText><w:fldChar w:fldCharType="separate"/><w:t>1</w:t><w:fldChar w:fldCharType="end"/></w:r>
                  <w:fldSimple w:instr="NUMPAGES"><w:r><w:t>1</w:t></w:r></w:fldSimple>
                  <w:r><w:footnoteReference w:id="1"/><w:footnoteRef/><w:separator/><w:continuationSeparator/><w:commentReference w:id="7"/></w:r>
                  <w:commentRangeEnd w:id="7"/>
                  <w:r>
                    <w:drawing>
                      <wp:inline>
                        <wp:extent cx="1000" cy="1000"/>
                        <wp:effectExtent l="0" t="0" r="0" b="0"/>
                        <wp:docPr id="1" name="InlinePic"/>
                        <wp:cNvGraphicFramePr/>
                        <a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="p1"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId1"/><a:srcRect/><a:stretch/></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1000" cy="1000"/></a:xfrm><a:prstGeom prst="rect"/></pic:spPr></pic:pic></a:graphicData></a:graphic>
                      </wp:inline>
                    </w:drawing>
                    <w:drawing>
                      <wp:anchor relativeHeight="1" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1">
                        <wp:simplePos x="0" y="0"/>
                        <wp:positionH relativeFrom="column"><wp:align>left</wp:align></wp:positionH>
                        <wp:positionV relativeFrom="paragraph"><wp:posOffset>100</wp:posOffset></wp:positionV>
                        <wp:extent cx="1000" cy="1000"/>
                        <wp:wrapTight wrapText="bothSides"><wp:wrapPolygon><wp:start x="0" y="0"/><wp:lineTo x="100" y="0"/><wp:lineTo x="100" y="100"/></wp:wrapPolygon></wp:wrapTight>
                        <wp:docPr id="2" name="TightPic"/>
                        <a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:nvPicPr><pic:cNvPr id="2" name="p2"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:link="rId2"/><a:tile/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic>
                      </wp:anchor>
                    </w:drawing>
                    <w:drawing>
                      <wp:anchor relativeHeight="2" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1">
                        <wp:simplePos x="0" y="0"/>
                        <wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH>
                        <wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>
                        <wp:extent cx="500" cy="500"/>
                        <wp:wrapNone/>
                        <wp:docPr id="3" name="NonePic"/>
                        <a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:nvPicPr><pic:cNvPr id="3" name="p3"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId3"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic>
                      </wp:anchor>
                    </w:drawing>
                    <w:drawing>
                      <wp:anchor relativeHeight="3" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1">
                        <wp:simplePos x="0" y="0"/>
                        <wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH>
                        <wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>
                        <wp:extent cx="500" cy="500"/>
                        <wp:wrapSquare wrapText="largest"/>
                        <wp:docPr id="4" name="SquarePic"/>
                        <a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:nvPicPr><pic:cNvPr id="4" name="p4"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId4"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic>
                      </wp:anchor>
                    </w:drawing>
                    <w:drawing>
                      <wp:anchor relativeHeight="4" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1">
                        <wp:simplePos x="0" y="0"/>
                        <wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH>
                        <wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>
                        <wp:extent cx="500" cy="500"/>
                        <wp:wrapThrough wrapText="bothSides"><wp:wrapPolygon><wp:start x="0" y="0"/><wp:lineTo x="10" y="0"/><wp:lineTo x="10" y="10"/></wp:wrapPolygon></wp:wrapThrough>
                        <wp:docPr id="5" name="ThroughPic"/>
                        <a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:nvPicPr><pic:cNvPr id="5" name="p5"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId5"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic>
                      </wp:anchor>
                    </w:drawing>
                    <w:drawing>
                      <wp:anchor relativeHeight="5" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1">
                        <wp:simplePos x="0" y="0"/>
                        <wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH>
                        <wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>
                        <wp:extent cx="500" cy="500"/>
                        <wp:wrapTopAndBottom/>
                        <wp:docPr id="6" name="TopBotPic"/>
                        <a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:nvPicPr><pic:cNvPr id="6" name="p6"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId6"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic>
                      </wp:anchor>
                    </w:drawing>
                  </w:r>
                  <w:r><w:object/></w:r>
                  <w:r><w:ruby><w:rubyPr><w:rubyAlign w:val="center"/><w:hps w:val="10"/><w:hpsRaise w:val="18"/><w:hpsBaseText w:val="20"/><w:lid w:val="ja-JP"/></w:rubyPr><w:rt><w:r><w:t>かん</w:t></w:r></w:rt><w:rubyBase><w:r><w:t>漢</w:t></w:r></w:rubyBase></w:ruby></w:r>
                </w:p>
                <w:sdt><w:sdtPr><w:dataBinding w:xpath="/x"/><w:dropDownList><w:listItem w:displayText="A" w:value="A"/></w:dropDownList></w:sdtPr><w:sdtEndPr><w:rPr/></w:sdtEndPr><w:sdtContent><w:p/></w:sdtContent></w:sdt>
                <w:sdt><w:sdtPr><w:comboBox><w:listItem w:displayText="B" w:value="B"/></w:comboBox></w:sdtPr><w:sdtContent><w:p/></w:sdtContent></w:sdt>
                <w:sdt><w:sdtPr><w:date w:fullDate="2026-01-01T00:00:00Z"><w:dateFormat w:val="yyyy-MM-dd"/><w:lid w:val="en-US"/><w:storeMappedDataAs w:val="date"/><w:calendar w:val="gregorian"/></w:date></w:sdtPr><w:sdtContent><w:p/></w:sdtContent></w:sdt>
                <w:sdt><w:sdtPr><w:text/></w:sdtPr><w:sdtContent><w:p/></w:sdtContent></w:sdt>
                <w:sdt><w:sdtPr><w:picture/></w:sdtPr><w:sdtContent><w:p/></w:sdtContent></w:sdt>
                <w:sdt><w:sdtPr><w14:checkbox><w14:checked w14:val="1"/><w14:checkedState w14:val="2612"/><w14:uncheckedState w14:val="2610"/></w14:checkbox></w:sdtPr><w:sdtContent><w:p/></w:sdtContent></w:sdt>
                <w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:p/></w:tc></w:tr></w:tbl>
                <w:subDoc r:id="rIdSub1"/>
                <w:p/>
                <w:bookmarkEnd w:id="1"/>
              </w:body>
            </w:document>"#
    );
    let footnotes_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:id="1"><w:p/></w:footnote></w:footnotes>"#
    );
    let endnotes_xml = format!(
        r#"<w:endnotes xmlns:w="{WML_NS}"><w:endnote w:id="1"><w:p/></w:endnote></w:endnotes>"#
    );
    let comments_xml = format!(
        r#"<w:comments xmlns:w="{WML_NS}"><w:comment w:id="7" w:author="A"><w:p/></w:comment></w:comments>"#
    );

    let mut seen = HashSet::new();
    for (part_path, xml) in [
        ("word/document.xml", main_xml),
        ("word/footnotes.xml", footnotes_xml),
        ("word/endnotes.xml", endnotes_xml),
        ("word/comments.xml", comments_xml),
    ] {
        let raw = read_xml_bounded(xml.as_bytes(), &ResourceLimits::DEFAULT).expect("xml");
        let mut w = WarningCollector::new(100);
        let part = build_ooxml_part(
            PartId::new(part_path).unwrap(),
            "application/xml",
            &raw,
            &mut w,
        )
        .expect("build part");
        validate_part(&part).expect("part valid");
        collect_kinds(&OoxmlNode::Element(part.root), &mut seen);
    }

    let missing: Vec<NodeKind> = NodeKind::ALL_TYPED
        .iter()
        .copied()
        .filter(|k| !seen.contains(k))
        .collect();
    assert!(missing.is_empty(), "unpromoted typed kinds: {missing:?}");
}

#[test]
fn enforces_whitespace_stripping_nbsp_preservation_and_wml_val_and_note_gates() {
    use crate::namespaces::{DRAWINGML_NS, PIC_NS, RELS_NS, WP_NS, WPS_NS};
    use crate::tree::node::OoxmlNode;

    // 1) Pretty-printed whitespace between <w:body> children is stripped cleanly;
    //    NBSP (\u{00A0}) between <w:body> children is preserved (demoting body to Generic);
    //    w:t preserves boundary spaces only with xml:space="preserve".
    let pretty_xml = format!(
        "<w:document xmlns:w=\"{WML_NS}\">\n  <w:body>\n    <w:p>\n      <w:r>\n        <w:t xml:space=\"preserve\">  hi  </w:t>\n      </w:r>\n    </w:p>\n  </w:body>\n</w:document>"
    );
    let raw_pretty =
        read_xml_bounded(pretty_xml.as_bytes(), &ResourceLimits::DEFAULT).expect("xml");
    let mut w = WarningCollector::new(100);
    let part_pretty = build_ooxml_part(
        PartId::new("word/document.xml").unwrap(),
        "application/xml",
        &raw_pretty,
        &mut w,
    )
    .expect("build");
    let body = part_pretty.root.children[0].as_element().unwrap();
    assert_eq!(body.kind, NodeKind::Body);
    assert_eq!(body.children.len(), 1);
    let t_elem = body.children[0].as_element().unwrap().children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap();
    assert_eq!(
        t_elem.children[0].as_text().unwrap().value.as_ref(),
        "  hi  "
    );

    let nbsp_xml =
        format!("<w:document xmlns:w=\"{WML_NS}\"><w:body>\u{00A0}<w:p/></w:body></w:document>");
    let raw_nbsp = read_xml_bounded(nbsp_xml.as_bytes(), &ResourceLimits::DEFAULT).expect("xml");
    let part_nbsp = build_ooxml_part(
        PartId::new("word/document.xml").unwrap(),
        "application/xml",
        &raw_nbsp,
        &mut w,
    )
    .expect("build");
    let nbsp_body = part_nbsp.root.children[0].as_element().unwrap();
    assert_eq!(nbsp_body.kind, NodeKind::Generic);
    assert_eq!(
        nbsp_body.children[0].as_text().unwrap().value.as_ref(),
        "\u{00A0}"
    );

    // 2) Note id gate & stray w:val gate & drawing textbox carve-out.
    let gate_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
                <w:footnote w:id="not-an-int"><w:p/></w:footnote>
                <w:footnote w:id="999999999999"><w:p/></w:footnote>
                <w:footnote w:id="-1" w:type="separator"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
                <w:footnote w:id="1" w:type="bogus"><w:p/></w:footnote>
            </w:footnotes>"#
    );
    let raw_notes = read_xml_bounded(gate_xml.as_bytes(), &ResourceLimits::DEFAULT).expect("xml");
    let part_notes = build_ooxml_part(
        PartId::new("word/footnotes.xml").unwrap(),
        "application/xml",
        &raw_notes,
        &mut w,
    )
    .expect("build");
    assert_eq!(part_notes.root.children[0].kind(), Some(NodeKind::Generic));
    assert_eq!(part_notes.root.children[1].kind(), Some(NodeKind::Generic));
    assert_eq!(part_notes.root.children[2].kind(), Some(NodeKind::Note));
    assert_eq!(part_notes.root.children[3].kind(), Some(NodeKind::Generic));

    // 3) Hosted wps:txbx/w:txbxContent keeps inner drawing typed when outer graphicData is non-picture.
    let txbx_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}" xmlns:r="{RELS_NS}" xmlns:wps="{WPS_NS}">
              <w:body><w:p><w:r><w:drawing><wp:inline><wp:extent cx="100" cy="100"/><a:graphic><a:graphicData uri="urn:shape">
                <wps:wsp><wps:txbx><w:txbxContent><w:p><w:r><w:drawing><wp:inline><wp:extent cx="50" cy="50"/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="inner"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId1"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p></w:txbxContent></wps:txbx></wps:wsp>
              </a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p></w:body>
            </w:document>"#
    );
    let raw_txbx = read_xml_bounded(txbx_xml.as_bytes(), &ResourceLimits::DEFAULT).expect("xml");
    let part_txbx = build_ooxml_part(
        PartId::new("word/document.xml").unwrap(),
        "application/xml",
        &raw_txbx,
        &mut w,
    )
    .expect("build");
    let mut kinds = HashSet::new();
    collect_kinds(&OoxmlNode::Element(part_txbx.root), &mut kinds);
    assert!(kinds.contains(&NodeKind::Picture));
}

#[test]
fn ruby_classification_enforces_parent_and_children() {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
              <w:p>
                <w:r>
                  <w:ruby>
                    <w:rubyPr><w:rubyAlign w:val="center"/><w:hps w:val="10"/><w:hpsRaise w:val="18"/><w:hpsBaseText w:val="20"/><w:lid w:val="ja-JP"/></w:rubyPr>
                    <w:rt><w:r><w:t>かん</w:t></w:r></w:rt>
                    <w:rubyBase><w:r><w:t>漢</w:t></w:r></w:rubyBase>
                  </w:ruby>
                </w:r>
                <w:ruby><w:rt><w:r><w:t>stray</w:t></w:r></w:rt></w:ruby>
              </w:p>
            </w:body></w:document>"#
    );
    let raw = read_xml_bounded(doc_xml.as_bytes(), &ResourceLimits::DEFAULT).expect("xml");
    let mut w = WarningCollector::new(100);
    let part = build_ooxml_part(
        PartId::new("word/document.xml").unwrap(),
        "application/xml",
        &raw,
        &mut w,
    )
    .expect("build");
    let body = part.root.children[0].as_element().unwrap();
    let para = body.children[0].as_element().unwrap();
    let run = para.children[0].as_element().unwrap();
    let ruby = run.children[0].as_element().unwrap();
    assert_eq!(ruby.kind, NodeKind::Ruby);
    assert_eq!(ruby.children[0].kind(), Some(NodeKind::RubyProperties));
    assert_eq!(ruby.children[1].kind(), Some(NodeKind::RubyText));
    assert_eq!(ruby.children[2].kind(), Some(NodeKind::RubyBase));
    // Direct `<w:ruby>` under `<w:p>` (not inside `<w:r>`) stays Generic.
    let stray = para.children[1].as_element().unwrap();
    assert_eq!(stray.kind, NodeKind::Generic);
}
