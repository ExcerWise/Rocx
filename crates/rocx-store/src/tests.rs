use rocx_contracts::{PartId, ResourceLimits};

use crate::namespaces::{
    DGM_NS, DSP_NS, OLE_OFFICE_NS, ROCX_BARCODE_EXT_URI, ROCX_IMAGE_ADJUST_EXT_URI, WML_NS,
    XmlNamespace,
};
use crate::{
    NodeKind, OoxmlNode, REL_TYPE_AUDIO, REL_TYPE_DIAGRAM_COLORS, REL_TYPE_DIAGRAM_DATA,
    REL_TYPE_DIAGRAM_LAYOUT, REL_TYPE_DIAGRAM_QUICK_STYLE, REL_TYPE_MEDIA, REL_TYPE_OLE_OBJECT,
    REL_TYPE_PACKAGE, REL_TYPE_VIDEO, WarningCollector, build_ooxml_part,
    is_payload_relationship_type, read_xml_bounded, validate_part,
};

fn assert_m18_namespaces_and_relationships() {
    assert!(std::mem::size_of::<XmlNamespace>() <= 16);
    assert_eq!(
        DGM_NS,
        "http://schemas.openxmlformats.org/drawingml/2006/diagram"
    );
    assert_eq!(
        DSP_NS,
        "http://schemas.microsoft.com/office/drawing/2008/diagram"
    );
    assert_eq!(OLE_OFFICE_NS, "urn:schemas-microsoft-com:office:office");
    assert_eq!(
        ROCX_IMAGE_ADJUST_EXT_URI,
        "{8F4E6C1A-9E3B-4A7C-9D1E-5B2A7F8C1018}"
    );
    assert_eq!(
        ROCX_BARCODE_EXT_URI,
        "{9C3D1B2E-7A4F-4E91-8D2B-4A6C9E0F1802}"
    );

    assert_eq!(
        REL_TYPE_DIAGRAM_DATA,
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/diagramData"
    );
    assert_eq!(
        REL_TYPE_DIAGRAM_LAYOUT,
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/diagramLayout"
    );
    assert_eq!(
        REL_TYPE_DIAGRAM_COLORS,
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/diagramColors"
    );
    assert_eq!(
        REL_TYPE_DIAGRAM_QUICK_STYLE,
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/diagramQuickStyle"
    );
    assert_eq!(
        REL_TYPE_OLE_OBJECT,
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/oleObject"
    );
    assert_eq!(
        REL_TYPE_PACKAGE,
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/package"
    );
    assert_eq!(
        REL_TYPE_AUDIO,
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/audio"
    );
    assert_eq!(
        REL_TYPE_VIDEO,
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/video"
    );
    assert_eq!(
        REL_TYPE_MEDIA,
        "http://schemas.microsoft.com/office/2007/relationships/media"
    );
    assert!(is_payload_relationship_type(REL_TYPE_OLE_OBJECT));
    assert!(is_payload_relationship_type(REL_TYPE_PACKAGE));
    assert!(is_payload_relationship_type(REL_TYPE_AUDIO));
    assert!(is_payload_relationship_type(REL_TYPE_VIDEO));
    assert!(is_payload_relationship_type(REL_TYPE_MEDIA));
}

fn assert_m18_node_classification() {
    assert_eq!(NodeKind::ALL_TYPED.len(), 100);
    assert_eq!(NodeKind::Generic as u8, 100);

    let xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="{OLE_OFFICE_NS}">
              <w:body>
                <w:p>
                  <w:r>
                    <w:object w:dxaOrig="1440" w:dyaOrig="1440">
                      <v:shape id="_x0000_i1025" style="width:72pt;height:72pt"/>
                      <o:OLEObject Type="Embed" ProgID="Package"/>
                    </w:object>
                  </w:r>
                </w:p>
                <w:p><w:object/></w:p>
                <w:sdt>
                  <w:sdtPr><w:picture/></w:sdtPr>
                  <w:sdtContent><w:p/></w:sdtContent>
                </w:sdt>
                <w:p><w:picture/></w:p>
              </w:body>
            </w:document>"#
    );
    let raw = read_xml_bounded(xml.as_bytes(), &ResourceLimits::DEFAULT).expect("parse xml");
    let mut warnings = WarningCollector::new(100);
    let part = build_ooxml_part(
        PartId::new("word/document.xml").unwrap(),
        "application/xml",
        &raw,
        &mut warnings,
    )
    .expect("build part");
    validate_part(&part).expect("part valid");

    let body = part.root.children[0].as_element().expect("body");
    let p_obj = body.children[0].as_element().expect("p_obj");
    assert_eq!(p_obj.kind, NodeKind::Paragraph);
    let r_obj = p_obj.children[0].as_element().expect("r_obj");
    assert_eq!(r_obj.kind, NodeKind::Run);
    let obj = r_obj.children[0].as_element().expect("w:object");
    assert_eq!(obj.kind, NodeKind::EmbeddedObject);

    let p_stray_obj = body.children[1].as_element().expect("p_stray_obj");
    assert_eq!(p_stray_obj.kind, NodeKind::Paragraph);
    assert_eq!(p_stray_obj.children[0].kind(), Some(NodeKind::Generic));

    let sdt = body.children[2].as_element().expect("sdt");
    assert_eq!(sdt.kind, NodeKind::ContentControl);
    let sdt_pr = sdt.children[0].as_element().expect("sdtPr");
    assert_eq!(sdt_pr.kind, NodeKind::ContentControlProperties);
    let sdt_pic = sdt_pr.children[0].as_element().expect("w:picture");
    assert_eq!(sdt_pic.kind, NodeKind::ContentControlPicture);

    let p_stray_pic = body.children[3].as_element().expect("p_stray_pic");
    assert_eq!(p_stray_pic.kind, NodeKind::Paragraph);
    assert_eq!(p_stray_pic.children[0].kind(), Some(NodeKind::Generic));
    let _ = OoxmlNode::Element(part.root);
}

fn assert_m18_negative_classification_gates() {
    let xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:r><w:object w:val="bad"/></w:r></w:p>
                <w:p><w:r><w:object><w:p/></w:object></w:r></w:p>
                <w:sdt>
                  <w:sdtPr><w:picture><w:p/></w:picture></w:sdtPr>
                  <w:sdtContent><w:p/></w:sdtContent>
                </w:sdt>
                <w:sdt>
                  <w:sdtPr><w:text/><w:picture/></w:sdtPr>
                  <w:sdtContent><w:p/></w:sdtContent>
                </w:sdt>
              </w:body>
            </w:document>"#
    );
    let raw = read_xml_bounded(xml.as_bytes(), &ResourceLimits::DEFAULT).expect("parse xml");
    let mut warnings = WarningCollector::new(100);
    let part = build_ooxml_part(
        PartId::new("word/document.xml").unwrap(),
        "application/xml",
        &raw,
        &mut warnings,
    )
    .expect("build part");
    validate_part(&part).expect("part valid");

    let body = part.root.children[0].as_element().expect("body");

    let r_bad_attr = body.children[0].as_element().unwrap().children[0]
        .as_element()
        .unwrap();
    assert_eq!(r_bad_attr.kind, NodeKind::Run);
    assert_eq!(r_bad_attr.children[0].kind(), Some(NodeKind::Generic));

    let r_bad_child = body.children[1].as_element().unwrap().children[0]
        .as_element()
        .unwrap();
    assert_eq!(r_bad_child.kind, NodeKind::Run);
    assert_eq!(r_bad_child.children[0].kind(), Some(NodeKind::Generic));

    let sdt_nonempty_pic_pr = body.children[2].as_element().unwrap().children[0]
        .as_element()
        .unwrap();
    assert_eq!(sdt_nonempty_pic_pr.kind, NodeKind::ContentControlProperties);
    assert_eq!(
        sdt_nonempty_pic_pr.children[0].kind(),
        Some(NodeKind::Generic)
    );

    let sdt_dup_type = body.children[3].as_element().unwrap();
    assert_eq!(sdt_dup_type.kind, NodeKind::ContentControl);
    let sdt_dup_pr = sdt_dup_type.children[0].as_element().unwrap();
    assert_eq!(sdt_dup_pr.kind, NodeKind::Generic);
}

#[test]
fn m18_namespaces_relationships_and_node_classification() {
    assert_m18_namespaces_and_relationships();
    assert_m18_node_classification();
    assert_m18_negative_classification_gates();
}
